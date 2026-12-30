//! Boot SPI flash and the HS-SPI controller in front of it (0x40004000).
//!
//! The controller follows the FM4 HS-SPI block in direct mode. The flash answers as a 16 MB
//! Macronix part with no SFDP table, which makes the firmware use plain fast reads: the real
//! part number isn't known, and the choice only changes which read command is used.
use std::collections::VecDeque;

/// Where the controller is.
pub const BASE: u32 = 0x4000_4000;
/// Changes are noted by blocks of this size.
pub const BLOCK: usize = 0x1_0000;

#[cfg_attr(feature = "probe", derive(Clone))]
pub struct Flash {
    pub data: Vec<u8>,
    selected: Vec<u8>,
    out: VecDeque<u8>,
    write_enable: bool,
    status: u8,
    /// Sectors changed since power-on, by 64 KiB block.
    pub dirty: std::collections::BTreeSet<u32>,
    /// The same, but only until they are collected to be saved.
    pub unsaved: std::collections::BTreeSet<u32>,
    /// Pages programmed and areas erased.
    pub writes: u64,
    pub unknown: Vec<u8>,
}

impl Flash {
    pub fn new(data: Vec<u8>) -> Self {
        Flash {
            data,
            selected: vec![],
            out: VecDeque::new(),
            write_enable: false,
            status: 0,
            dirty: Default::default(),
            unsaved: Default::default(),
            writes: 0,
            unknown: vec![],
        }
    }

    fn address(&self) -> usize {
        self.selected[1..4].iter().fold(0, |a, &b| a << 8 | b as usize) % self.data.len()
    }

    fn changed(&mut self, at: usize, size: usize) {
        let blocks = (at / BLOCK) as u32..(at + size).div_ceil(BLOCK) as u32;
        self.dirty.extend(blocks.clone());
        self.unsaved.extend(blocks);
        self.writes += 1;
    }

    fn deselect(&mut self) {
        let s = std::mem::take(&mut self.selected);
        self.out.clear();
        let Some(&op) = s.first() else { return };
        let addr = if s.len() >= 4 { s[1..4].iter().fold(0, |a, &b| a << 8 | b as usize) % self.data.len() } else { 0 };
        match op {
            0x06 => self.write_enable = true,
            0x04 => self.write_enable = false,
            0x01 if s.len() > 1 => self.status = s[1] & 0xfc,
            0x02 if self.write_enable && s.len() > 4 => {
                let page = addr & !0xff;
                for (i, b) in s[4..].iter().enumerate() {
                    self.data[page | (addr + i) & 0xff] &= b;
                }
                self.changed(page, 0x100);
                self.write_enable = false;
            }
            0x20 | 0x52 | 0xd8 | 0xc7 | 0x60 if self.write_enable => {
                let size = match op {
                    0x20 => 0x1000,
                    0x52 => 0x8000,
                    0xd8 => 0x1_0000,
                    _ => self.data.len(),
                };
                let at = addr & !(size - 1);
                self.data[at..at + size].fill(0xff);
                self.changed(at, size);
                self.write_enable = false;
            }
            _ => {}
        }
    }

    /// Exchange one byte.
    fn exchange(&mut self, tx: u8) -> u8 {
        let n = self.selected.len();
        let op = self.selected.first().copied().unwrap_or(tx);
        let rx = match op {
            0x9f | 0xaf if n > 0 => [0xc2, 0x20, 0x18].get(n - 1).copied().unwrap_or(0xff),
            0x05 if n > 0 => self.status | (self.write_enable as u8) << 1,
            0x35 | 0x15 if n > 0 => 0,
            0x03 if n >= 4 => self.data[(self.address() + n - 4) % self.data.len()],
            0x0b if n >= 5 => self.data[(self.address() + n - 5) % self.data.len()],
            _ => 0xff,
        };
        if n == 0 && !matches!(tx, 0x9f | 0xaf | 0x05 | 0x35 | 0x15 | 0x03 | 0x0b | 0x06 | 0x04 | 0x01 | 0x02 | 0x20 | 0x52 | 0xd8 | 0xc7 | 0x60 | 0x5a)
            && !self.unknown.contains(&tx)
        {
            self.unknown.push(tx);
        }
        // Reads can be long; only the header matters once the address is in.
        if n < 5 || op == 0x02 {
            self.selected.push(tx);
        } else {
            self.advance();
        }
        rx
    }

    /// Step a streaming read without storing what was clocked out.
    fn advance(&mut self) {
        let a = self.address() + 1;
        for (i, b) in [16, 8, 0].into_iter().enumerate() {
            self.selected[1 + i] = (a >> b) as u8;
        }
    }
}

#[cfg_attr(feature = "probe", derive(Clone))]
pub struct Controller {
    regs: [u32; 64],
    rx: VecDeque<u8>,
    active: bool,
    left: Option<u32>,
    /// Slave select was released, seen by the receive and transmit sides.
    released: [bool; 2],
    pub flash: Flash,
}

const TX_ONLY: [u8; 3] = [8, 9, 10];
const RX_ONLY: [u8; 3] = [4, 5, 6];

impl Controller {
    pub fn new(data: Vec<u8>) -> Self {
        Controller { regs: [0; 64], rx: VecDeque::new(), active: false, left: None, released: [false; 2], flash: Flash::new(data) }
    }

    fn byte(&self, off: u32) -> u8 {
        (self.regs[off as usize / 4] >> (8 * (off & 3))) as u8
    }

    fn protocol(&self) -> u8 {
        self.byte(0x3b) & 15
    }

    fn receiving(&self) -> bool {
        self.active && RX_ONLY.contains(&self.protocol())
    }

    /// How many bytes are left if they are sent and received at once, with room in the FIFO.
    pub fn exchanging(&self) -> u32 {
        if self.active && self.protocol() == 0 && self.rx.len() < 15 { self.left.unwrap_or(u32::MAX) } else { 0 }
    }

    fn release(&mut self) {
        if self.active {
            self.flash.deselect();
        }
        self.active = false;
        self.released = [true; 2];
    }

    fn clock(&mut self, tx: u8) {
        let rx = self.flash.exchange(tx);
        if !TX_ONLY.contains(&self.protocol()) {
            self.rx.push_back(rx);
        }
        if let Some(n) = &mut self.left {
            *n -= 1;
            if *n == 0 {
                self.release();
            }
        }
    }

    pub fn read(&mut self, off: u32, size: u32) -> u32 {
        let word = match off & !3 {
            // MCTRL: module enabled status follows the enable bit.
            0x00 => self.regs[0] & !0x10 | (self.regs[0] & 1) << 4,
            // TXF: empty; slave select released.
            0x14 => 2 | (self.released[1] as u32) << 6,
            0x20 => (self.released[0] as u32) << 6,
            0x40 => {
                let level = if self.receiving() { 16 } else { self.rx.len().min(16) as u32 };
                level << 8 | self.active as u32
            }
            0x90..=0xcc => {
                let n = if size == 4 { 4 } else { 1 };
                let mut v = 0;
                for i in 0..n {
                    if self.receiving() {
                        self.clock(0);
                    }
                    v |= (self.rx.pop_front().unwrap_or(0) as u32) << (8 * i);
                }
                return v;
            }
            o => self.regs[o as usize / 4 & 63],
        };
        let v = word >> (8 * (off & 3));
        if size == 4 { v } else { v & ((1 << (8 * size)) - 1) }
    }

    pub fn write(&mut self, off: u32, size: u32, v: u32) {
        if (0x50..0x90).contains(&off) {
            // Commands go as bytes. For DMA the FIFO is made 32 bits wide.
            let wide = size == 4 && self.regs[0x4c / 4] >> 8 & 3 == 3;
            for b in &v.to_le_bytes()[..if wide { 4 } else { 1 }] {
                if self.active {
                    self.clock(*b);
                }
            }
            return;
        }
        let i = off as usize / 4 & 63;
        let mask = if size == 4 { u32::MAX } else { ((1 << (8 * size)) - 1) << (8 * (off & 3)) };
        self.regs[i] = self.regs[i] & !mask | v << (8 * (off & 3)) & mask;
        match off & !3 {
            0x1c if v >> 6 & 1 == 1 => self.released[1] = false,
            0x28 if v >> 6 & 1 == 1 => self.released[0] = false,
            0x38 => {
                if self.byte(0x39) & 1 == 1 && mask & 0xff00 != 0 {
                    self.release();
                }
                if mask & 0xff != 0 && v & 1 == 1 {
                    self.active = true;
                    self.released = [false; 2];
                    let by_count = self.regs[0x34 / 4] >> 1 & 1 == 1;
                    self.left = by_count.then_some(self.regs[0x3c / 4] & 0xffff);
                    self.regs[0x38 / 4] &= !0xff;
                }
            }
            0x4c if v >> 12 & 1 == 1 => {
                self.rx.clear();
                self.regs[i] &= !(1 << 12);
            }
            _ => {}
        }
    }

    /// Whether DMA may store the next word for the flash: bit 9 allows it.
    pub fn dma_wanted(&self) -> bool {
        self.active && self.regs[0x34 / 4] >> 9 & 1 == 1
    }

    pub fn dma_ready(&self) -> bool {
        self.active && self.regs[0x34 / 4] >> 8 & 1 == 1 || self.receiving()
    }
}
