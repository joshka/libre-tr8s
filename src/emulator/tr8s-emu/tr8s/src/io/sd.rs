//! The SD card controller at 0x40005000 and the card in it.
//!
//! The registers are those of the Toshiba/Renesas SDHI block, with every 16-bit register in its own
//! word. Data goes through DMA controller 0, channel 3, and a second window on the buffer at 0x40003000.
use crate::card::{BLOCK, Shared};
use std::collections::VecDeque;

pub const BASE: u32 = 0x4000_5000;
/// Where DMA reaches the data buffer.
pub const FIFO: u32 = 0x4000_3000;
pub const IRQ: usize = 47;

// INFO1.
const RESPONSE_END: u32 = 1 << 0;
const ACCESS_END: u32 = 1 << 2;
const REMOVED: u32 = 1 << 3;
const INSERTED: u32 = 1 << 4;
const PRESENT: u32 = 1 << 5;
const LOCKED: u32 = 1 << 7;
const EVENTS1: u32 = RESPONSE_END | ACCESS_END | REMOVED | INSERTED;
// INFO2.
const DATA_TIMEOUT: u32 = 1 << 3;
const NO_RESPONSE: u32 = 1 << 6;
const READ_READY: u32 = 1 << 8;
const WRITE_READY: u32 = 1 << 9;
const CLOCK_IDLE: u32 = 1 << 13;
const BUSY: u32 = 1 << 14;
const EVENTS2: u32 = 0x837f;

// Card status bits.
const OUT_OF_RANGE: u32 = 1 << 31;
const LOCKED_WRITE: u32 = 1 << 26;
const ILLEGAL: u32 = 1 << 22;
const READY: u32 = 1 << 8;
const APP: u32 = 1 << 5;

/// The card's address, once it has one. Any number but zero will do.
const RCA: u32 = 0x0001;
/// The clock that the divisor divides, in Hz.
const CLOCK: u64 = 39_000_000;
/// How long the card takes to store what was written, in microseconds. A guess.
const STORE_US: u64 = 200;

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Idle = 0,
    Ready = 1,
    Identify = 2,
    Standby = 3,
    Transfer = 4,
    Sending = 5,
    Receiving = 6,
}

#[derive(Clone, Copy, PartialEq)]
enum Flow {
    None,
    /// To the machine: blocks of the card from here, or what is in the buffer already.
    Read { block: Option<u32>, left: u32 },
    Write { block: u32, left: u32 },
}

/// What the controller and the card's own registers need to know of a card.
#[cfg_attr(feature = "probe", derive(Clone))]
struct Socketed {
    card: Shared,
    size: u64,
    blocks: u32,
    high_capacity: bool,
    locked: bool,
}

#[cfg_attr(feature = "probe", derive(Clone))]
pub struct Sd {
    card: Option<Socketed>,
    regs: [u32; 0x90],
    info1: u32,
    info2: u32,
    mask1: u32,
    mask2: u32,
    response: [u32; 4],
    buffer: VecDeque<u8>,
    flow: Flow,
    /// Data blocks are ready to move from here on.
    data_at: u64,
    /// The card is storing data until then.
    busy_until: u64,
    /// A response, and the INFO bits it brings, arrive then.
    answer: Option<(u64, u32, u32)>,
    state: State,
    app: bool,
    high_speed: bool,
    now: u64,
    hz: u64,
    pub commands: u64,
    pub blocks_read: u64,
    pub blocks_written: u64,
    /// Commands the card doesn't know.
    pub unknown: Vec<u32>,
}

impl Sd {
    pub fn new(hz: u64) -> Self {
        Sd {
            card: None,
            regs: [0; 0x90],
            info1: 0,
            info2: 0,
            mask1: 0x31d,
            mask2: 0x8b7f,
            response: [0; 4],
            buffer: VecDeque::new(),
            flow: Flow::None,
            data_at: 0,
            busy_until: 0,
            answer: None,
            state: State::Idle,
            app: false,
            high_speed: false,
            now: 0,
            hz,
            commands: 0,
            blocks_read: 0,
            blocks_written: 0,
            unknown: vec![],
        }
    }

    /// Puts a card in, or takes it out, and returns the one that was there.
    pub fn insert(&mut self, card: Option<Shared>) -> Option<Shared> {
        if self.card.is_some() {
            self.info1 |= REMOVED;
            if self.flow != Flow::None {
                self.info2 |= DATA_TIMEOUT;
            }
        }
        if card.is_some() {
            self.info1 |= INSERTED;
        }
        self.flow = Flow::None;
        self.buffer.clear();
        self.busy_until = 0;
        self.state = State::Idle;
        self.app = false;
        self.high_speed = false;
        let card = card.map(|card| {
            let c = card.lock().unwrap();
            let (size, blocks, high_capacity, locked) = (c.size(), c.blocks(), c.high_capacity(), c.locked);
            drop(c);
            Socketed { card, size, blocks, high_capacity, locked }
        });
        std::mem::replace(&mut self.card, card).map(|c| c.card)
    }

    pub fn card(&self) -> Option<&Shared> {
        self.card.as_ref().map(|c| &c.card)
    }

    fn us(&self, us: u64) -> u64 {
        us * self.hz / 1_000_000
    }

    fn reg(&self, off: u32) -> u32 {
        self.regs[off as usize / 4]
    }

    /// CPU cycles that `clocks` of the card's clock take.
    fn clocks(&self, clocks: u64) -> u64 {
        // The low byte is a quarter of the divisor, with 0 for 2 and 0xFF for 1.
        let divisor = match self.reg(0x48) & 0xff {
            0xff => 1,
            0 => 2,
            n => 4 * n as u64,
        };
        clocks * divisor * self.hz / CLOCK
    }

    fn block_time(&self) -> u64 {
        // Four data lines, or one while option bit 15 is set, and the checksum.
        self.clocks(if self.reg(0x50) >> 15 & 1 == 1 { 4096 + 18 } else { 1024 + 18 })
    }

    pub fn owns(a: u32) -> bool {
        (BASE..BASE + 0x240).contains(&a) || a == FIFO
    }

    /// Registers a private copy may use without reaching the card: all but the command and the data buffer.
    #[cfg(feature = "probe")]
    pub(crate) fn settings(a: u32) -> bool {
        Self::owns(a) && a != FIFO && !matches!(a - BASE, 0..4 | 0x60..0x64)
    }

    pub fn read(&mut self, a: u32, size: u32) -> u32 {
        let off = a.wrapping_sub(BASE);
        if a == FIFO || (0x60..0x64).contains(&off) {
            return self.take(size);
        }
        let v = match off & !3 {
            // The number of sockets the block supports, or so the driver's check for 0x400 suggests.
            0x04 => 0x400 | self.reg(4) & 3,
            // Every register shows 16 bits of the response, and even ones may show 32 (RA family manuals).
            0x18 => self.response[0],
            0x20 => self.response[1],
            0x28 => self.response[2],
            0x30 => self.response[3],
            0x1c => self.response[0] >> 16,
            0x24 => self.response[1] >> 16,
            0x2c => self.response[2] >> 16,
            0x34 => self.response[3] >> 16,
            0x38 => match &self.card {
                Some(c) => self.info1 | PRESENT | if c.locked { LOCKED } else { 0 },
                None => self.info1,
            },
            0x3c => self.info2 | if self.busy() { BUSY } else { CLOCK_IDLE },
            0x40 => self.mask1,
            0x44 => self.mask2,
            off => self.reg(off),
        };
        let v = v >> (8 * (a & 3));
        if size == 4 { v } else { v & ((1 << (8 * size)) - 1) }
    }

    pub fn write(&mut self, a: u32, size: u32, v: u32, now: u64) {
        self.now = now;
        let off = a.wrapping_sub(BASE);
        if a == FIFO || (0x60..0x64).contains(&off) {
            return self.put(v, size);
        }
        match off & !3 {
            0x00 => {
                self.regs[0] = v;
                self.command(v);
            }
            // Writing 0 to an event clears it.
            0x38 => self.info1 &= v | !EVENTS1,
            0x3c => self.info2 &= v | !EVENTS2,
            0x40 => self.mask1 = v,
            0x44 => self.mask2 = v,
            0x1c0 => {
                self.regs[0x1c0 / 4] = v;
                if v & 1 == 0 {
                    // Reset: transfers end, card detection stays.
                    self.flow = Flow::None;
                    self.buffer.clear();
                    self.answer = None;
                    self.info1 &= REMOVED | INSERTED;
                    self.info2 = 0;
                }
            }
            off => self.regs[off as usize / 4] = v,
        }
    }

    fn busy(&self) -> bool {
        self.answer.is_some() || self.flow != Flow::None || self.now < self.busy_until
    }

    pub fn interrupt(&self) -> bool {
        self.info1 & !self.mask1 & EVENTS1 != 0 || self.info2 & !self.mask2 & EVENTS2 != 0
    }

    /// Bytes in one block of a transfer.
    fn block_len(&self) -> usize {
        (self.reg(0x4c) & 0x3ff).clamp(1, 512) as usize
    }

    pub fn next_event(&self) -> u64 {
        let data = if self.flow != Flow::None && self.now < self.data_at { self.data_at } else { u64::MAX };
        self.answer.map_or(u64::MAX, |a| a.0).min(data).min(if self.now < self.busy_until { self.busy_until } else { u64::MAX })
    }

    pub fn poll(&mut self, now: u64) {
        self.now = now;
        if let Some((at, one, two)) = self.answer
            && now >= at
        {
            self.info1 |= one;
            self.info2 |= two;
            self.answer = None;
        }
        self.fill();
    }

    /// Fetch the next block for the machine to read.
    fn fill(&mut self) {
        if self.answer.is_some() || self.now < self.data_at {
            return;
        }
        match self.flow {
            Flow::Read { block, left } if left > 0 && self.buffer.is_empty() => {
                if let (Some(n), Some(card)) = (block, &self.card) {
                    self.buffer.extend(card.card.lock().unwrap().read(n));
                    self.blocks_read += 1;
                }
                self.flow = Flow::Read { block: block.map(|n| n.wrapping_add(1)), left: left - 1 };
                self.info2 |= READ_READY;
            }
            Flow::Write { .. } => self.info2 |= WRITE_READY,
            _ => {}
        }
    }

    /// Whether DMA may move the next part, reading or writing. The driver enables this with 0x1B0 bit 1.
    pub fn dma_ready(&self, reading: bool) -> bool {
        self.reg(0x1b0) & 2 != 0
            && self.answer.is_none()
            && match self.flow {
                Flow::Read { .. } => reading && !self.buffer.is_empty(),
                Flow::Write { .. } => !reading && self.now >= self.data_at,
                Flow::None => false,
            }
    }

    fn take(&mut self, size: u32) -> u32 {
        let mut v = 0;
        for i in 0..size {
            v |= (self.buffer.pop_front().unwrap_or(0) as u32) << (8 * i);
        }
        if let Flow::Read { left, .. } = self.flow
            && self.buffer.is_empty()
        {
            if left == 0 {
                self.flow = Flow::None;
                if self.state == State::Sending && self.reg(0) & 0x3f != 18 {
                    self.state = State::Transfer;
                }
                self.info1 |= ACCESS_END;
            } else {
                self.data_at = self.data_at.max(self.now) + self.block_time();
            }
        }
        v
    }

    fn put(&mut self, v: u32, size: u32) {
        let Flow::Write { block, left } = self.flow else { return };
        self.buffer.extend(&v.to_le_bytes()[..size as usize]);
        if self.buffer.len() < BLOCK {
            return;
        }
        let mut data = [0; BLOCK];
        data.iter_mut().zip(self.buffer.drain(..)).for_each(|(d, b)| *d = b);
        if let Some(card) = &self.card {
            card.card.lock().unwrap().write(block, data);
            self.blocks_written += 1;
        }
        self.data_at = self.data_at.max(self.now) + self.block_time();
        if left > 1 {
            self.flow = Flow::Write { block: block + 1, left: left - 1 };
            return;
        }
        self.flow = Flow::None;
        self.busy_until = self.data_at + self.us(STORE_US);
        if self.reg(0) & 0x3f == 24 {
            self.state = State::Transfer;
        }
        self.info1 |= ACCESS_END;
    }

    fn command(&mut self, v: u32) {
        self.commands += 1;
        let index = v & 0x3f;
        let arg = self.reg(8) & 0xffff | self.reg(0xc) << 16;
        // A command and its response are 48 bits each, and 136 for the long ones.
        let done = self.now + self.clocks(48 + 8 + if matches!(index, 2 | 9 | 10) { 136 } else { 48 });
        // Bit 8 of STOP makes SECCNT count blocks.
        let count = if v >> 13 & 1 == 1 || matches!(index, 18 | 25) { self.reg(0x14).max(1) } else { 1 };
        let app = std::mem::take(&mut self.app);
        self.buffer.clear();
        self.flow = Flow::None;
        // The clock is off, or nobody is there.
        if self.card.is_none() || self.reg(0x48) & 0x100 == 0 {
            self.answer = Some((self.now + self.clocks(640), 0, NO_RESPONSE));
            return;
        }
        let answered = if app { self.app_command(index) } else { self.card_command(index, arg, count) };
        if answered || index == 0 {
            self.answer = Some((done, RESPONSE_END, 0));
        } else {
            // 5 asks for an input/output card, and 7 with another address lets go of this one.
            if !matches!(index, 5 | 7) && !self.unknown.contains(&(v & 0xffff)) {
                self.unknown.push(v & 0xffff);
            }
            self.answer = Some((done, 0, NO_RESPONSE));
        }
        if self.flow != Flow::None {
            self.data_at = done + self.block_time();
        }
    }

    fn status(&self) -> u32 {
        if self.now < self.busy_until { 7 << 9 } else { READY | (self.state as u32) << 9 }
    }

    /// A small block the card sends about itself, padded to the length asked for.
    fn send(&mut self, bytes: &[u8]) {
        self.buffer.extend(bytes);
        self.buffer.resize(self.block_len(), 0);
        self.flow = Flow::Read { block: None, left: 0 };
        self.info2 |= READ_READY;
    }

    fn card_command(&mut self, index: u32, arg: u32, count: u32) -> bool {
        let status = self.status();
        let addressed = arg >> 16 == RCA;
        match index {
            0 => {
                self.state = State::Idle;
                self.high_speed = false;
            }
            2 if self.state == State::Ready => {
                self.state = State::Identify;
                self.long(cid());
            }
            3 if matches!(self.state, State::Identify | State::Standby) => {
                self.response[0] = RCA << 16 | status & 0x1fff;
                self.state = State::Standby;
            }
            6 if self.state == State::Transfer => {
                self.response[0] = status;
                let wanted = arg & 15;
                if arg >> 31 == 1 && wanted < 2 {
                    self.high_speed = wanted == 1;
                }
                // Function group 1 offers normal and high speed; the others only their first function.
                let chosen = if wanted < 2 { wanted as u8 } else if wanted == 15 { self.high_speed as u8 } else { 15 };
                let mut s = [0u8; 64];
                s[1] = 100;
                for group in 0..6 {
                    s[3 + 2 * group] = 1;
                }
                s[13] = 3;
                s[16] = chosen;
                self.send(&s);
            }
            7 => {
                if !addressed {
                    // Another card was chosen, and there is none.
                    if self.state == State::Transfer {
                        self.state = State::Standby;
                    }
                    return false;
                }
                self.response[0] = status;
                self.state = State::Transfer;
            }
            8 if arg >> 8 & 15 == 1 => self.response[0] = arg & 0xfff,
            9 if addressed => self.long(self.csd()),
            10 if addressed => self.long(cid()),
            12 => {
                self.response[0] = status;
                if matches!(self.state, State::Sending | State::Receiving) {
                    self.state = State::Transfer;
                }
            }
            13 if addressed => self.response[0] = status,
            16 => self.response[0] = status | if arg > 512 { 1 << 29 } else { 0 },
            17 | 18 | 24 | 25 if self.state == State::Transfer => {
                let Some(card) = &self.card else { return false };
                let block = if card.high_capacity { arg } else { arg / BLOCK as u32 };
                let writing = index >= 24;
                self.response[0] = status;
                if block.checked_add(count).is_none_or(|end| end > card.blocks) {
                    self.response[0] |= OUT_OF_RANGE;
                } else if writing && card.locked {
                    self.response[0] |= LOCKED_WRITE;
                } else if writing {
                    self.state = State::Receiving;
                    self.flow = Flow::Write { block, left: count };
                } else {
                    self.state = State::Sending;
                    self.flow = Flow::Read { block: Some(block), left: count };
                }
            }
            55 if arg >> 16 == RCA || self.state == State::Idle => {
                self.app = true;
                self.response[0] = status | APP;
            }
            _ => return false,
        }
        true
    }

    fn app_command(&mut self, index: u32) -> bool {
        let status = self.status() | APP;
        self.response[0] = status;
        match index {
            // The bus width: the host sets its own side in register 0x50.
            6 => {}
            // Whether the card pulls up its detection line, which this socket does not use.
            42 => {}
            // The card's state, 64 bytes: four data lines, then nothing the firmware asks about.
            13 => self.send(&[0x80]),
            // Blocks to erase before writing is only a hint.
            23 => {}
            41 => {
                self.state = State::Ready;
                let high = self.card.as_ref().is_some_and(|c| c.high_capacity);
                // A card for 2.7 to 3.6 V, ready at once.
                self.response[0] = 0x80ff_8000 | (high as u32) << 30;
            }
            // Version 2, one and four data lines.
            51 => self.send(&[0x02, 0x25, 0, 0, 0, 0, 0, 0]),
            _ => {
                self.response[0] |= ILLEGAL;
                return false;
            }
        }
        true
    }

    /// A 128-bit response. The controller keeps all but the checksum, from bit 0 up.
    fn long(&mut self, bits: u128) {
        self.response = std::array::from_fn(|i| (bits >> 8 >> (32 * i)) as u32);
    }

    /// The card's description of its size and speed.
    fn csd(&self) -> u128 {
        let Some(card) = &self.card else { return 0 };
        let field = |at: u32, v: u64| (v as u128) << at;
        // Speeds and command classes as common cards give them.
        let common = field(112, 0x0e) | field(96, 0x32) | field(84, 0x5b5) | field(46, 1) | field(39, 0x7f) | field(26, 2) | field(22, 9) | 1;
        if card.high_capacity {
            common | field(126, 1) | field(80, 9) | field(48, card.size / (512 << 10) - 1)
        } else {
            // Size is (C_SIZE + 1) * 2^(C_SIZE_MULT + 2) blocks of 2^READ_BL_LEN bytes.
            let shift = if card.size > 1 << 30 { 10 } else { 9 };
            common & !field(22, 15) | field(22, shift) | field(80, shift) | field(47, 7) | field(62, (card.size >> (shift + 9)) - 1)
        }
    }
}

/// The card's identity: made up, and says so.
fn cid() -> u128 {
    let mut id = [0u8; 16];
    id[3..8].copy_from_slice(b"TR8SE");
    id[8] = 0x10;
    id[12] = 1;
    // Made in January 2026.
    id[13..15].copy_from_slice(&[0x01, 0xa1]);
    id[15] = 1;
    u128::from_be_bytes(id)
}
