//! The USB device controller at 0x40062000, and the interrupt gate for its endpoints at 0x40080340.
//!
//! Works with v3.00 and with libre-tr8s's usbdiag, which use it differently. A computer is simulated in
//! `host`. See docs/hardware.md.
//!
//! Endpoint registers for endpoint n: control at 0x100 + 8n, status at 0x104 + 8n, received length
//! at 0x70 + 8n, FIFOs at 0x180 + 4n (to the computer) and 0x1C0 + 4n (from it).
pub mod host;
pub mod midi;

pub const BASE: u32 = 0x4006_2000;
pub const SIZE: u32 = 0x400;
/// Interrupt of the whole controller; endpoint n from 3 up also has its own, 0x68 + n.
pub const IRQ: usize = 20;
pub const ENDPOINT_IRQ: usize = 0x68;
/// Which endpoints may interrupt, and which have something new: bit n - 1 for endpoint n.
pub const GATE: u32 = 0x4008_0340;
pub const LATCH: u32 = 0x4008_0344;

const CTRL: u32 = 0x00;
const CTRL_RESET: u32 = 1 << 3;
const CONFIG: u32 = 0x04;
/// Holds the D+ pull-up off, so that a computer sees nothing.
const DETACHED: u32 = 1 << 5;
const EVENTS: u32 = 0x08;
const EP_MASK: u32 = 0x0c;
const EP_EVENTS: u32 = 0x10;
const IFACE_COUNTS: u32 = 0xfc;
const IFACE_MASK: u32 = 0x178;
const IFACE_STATE: u32 = 0x17c;
const TABLE: u32 = 0x200;

// Bits of EVENTS. The same bits of CONFIG mask them, and writing 0 clears them.
const CONFIGURED: u32 = 1 << 30;
const BUS_RESET: u32 = 1 << 29;
const SPEED_KNOWN: u32 = 1 << 28;
const SETUP: u32 = 1 << 27;

// Endpoint status. Bits 16 to 23 are events: writing 0 clears them, and the same bits of the control
// word mask them. The low bits show the buffers, and writing 1 passes one on.
const EP0_IN_FREE: u32 = 1 << 3;
const EP0_OUT_FULL: u32 = 1 << 4;
const IN_FREE: u32 = 1 << 2;
const OUT_FULL: u32 = 1 << 3;
/// A data endpoint's buffer is ready for the firmware. On endpoint 0, only the one to the computer.
const READY: u32 = 1 << 16;
const EP0_RECEIVED: u32 = 1 << 17;
const EP0_STALLED: u32 = 1 << 23;
const EP_EVENT_BITS: u32 = 0xff << 16;

/// First and last table entries of each endpoint, the same for v3.00 and usbdiag.
const SLOTS: [(usize, usize); 15] =
    [(1, 1), (0, 0), (0, 0), (2, 3), (4, 4), (5, 6), (7, 7), (8, 8), (9, 9), (10, 10), (0, 0), (0, 0), (11, 11), (12, 21), (22, 31)];
/// Where each interface's setting is in IFACE_STATE, and its number of settings in IFACE_COUNTS.
const SETTING: [(u32, u32); 7] = [(10, 2), (12, 4), (16, 4), (20, 2), (22, 2), (24, 2), (26, 2)];
const COUNT: [(u32, u32); 7] = [(2, 2), (4, 4), (8, 4), (12, 2), (14, 2), (16, 2), (18, 2)];

fn field(v: u32, (at, width): (u32, u32)) -> u32 {
    v >> at & ((1 << width) - 1)
}

#[derive(Default, Clone)]
struct Endpoint {
    control: u32,
    events: u32,
    /// Bytes the firmware has put in the FIFO so far.
    filling: Vec<u8>,
    /// A packet on its way to the computer.
    sent: Option<Vec<u8>>,
    /// A packet from the computer, and how much of it the firmware has read.
    received: Option<(Vec<u8>, usize)>,
}

/// How the device answers a packet.
#[derive(Debug, PartialEq)]
pub enum Answer<T> {
    Ack(T),
    /// Not ready: ask again.
    Nak,
    Stall,
}

pub struct Usb {
    regs: Vec<u32>,
    eps: Vec<Endpoint>,
    events: u32,
    gate: u32,
    latch: u32,
    pub host: host::Host,
}

impl Default for Usb {
    fn default() -> Self {
        let mut usb = Usb { regs: vec![], eps: vec![], events: 0, gate: 0, latch: 0, host: Default::default() };
        usb.reset();
        usb
    }
}

impl Usb {
    fn reset(&mut self) {
        self.regs = vec![0; SIZE as usize / 4];
        self.eps = vec![Endpoint { control: EP_EVENT_BITS, ..Default::default() }; 15];
        self.events = 0;
        // Guess: everything masked and D+ off. v3.00 keeps bits 31 and 26 as it finds them, and
        // clears bit 5 only once it is ready for a computer.
        self.regs[CONFIG as usize / 4] = 0xff00_0000 | DETACHED;
    }

    fn reg(&self, off: u32) -> u32 {
        self.regs[off as usize / 4]
    }

    pub fn attached(&self) -> bool {
        self.reg(CONFIG) & DETACHED == 0
    }

    /// The table entry that defines a data endpoint in the settings now chosen.
    fn slot(&self, ep: usize) -> Option<u32> {
        let (first, last) = SLOTS[ep];
        let config = self.events >> 20 & 15;
        (first.max(2)..=last).map(|n| self.reg(TABLE + 4 * n as u32)).find(|&s| {
            let setting = SETTING.get((s >> 11 & 15) as usize).map(|&f| field(self.reg(IFACE_STATE), f));
            s & 15 == ep as u32 && s >> 7 & 15 == config && setting == Some(s >> 15 & 15)
        })
    }

    /// Whether an endpoint sends to the computer. This has to work before a configuration is chosen.
    fn sends(&self, ep: usize) -> bool {
        let (first, last) = SLOTS[ep];
        (first.max(2)..=last).map(|n| self.reg(TABLE + 4 * n as u32)).any(|s| s & 31 == ep as u32 | 16)
    }

    fn raise(&mut self, ep: usize, event: u32) {
        self.eps[ep].events |= event;
        if ep >= 3 {
            self.latch |= 1 << (ep - 1);
        }
    }

    /// Empty an endpoint's buffers, which leaves one free for the firmware to fill.
    fn clear(&mut self, ep: usize) {
        let e = &mut self.eps[ep];
        (e.filling, e.sent, e.received) = (vec![], None, None);
        e.events &= !(READY | EP0_RECEIVED);
        if ep == 0 || self.sends(ep) {
            self.raise(ep, READY);
        }
    }

    fn endpoint_events(&self) -> u32 {
        self.eps.iter().enumerate().filter(|(_, e)| e.events & !e.control & EP_EVENT_BITS != 0).map(|(n, _)| 1 << n).sum()
    }

    pub fn interrupt(&self) -> bool {
        self.events & !self.reg(CONFIG) & 0xff00_0000 != 0
            || self.reg(IFACE_STATE) & !self.reg(IFACE_MASK) & 0x7f != 0
            || self.endpoint_events() & !self.reg(EP_MASK) != 0
    }

    /// The endpoints' own interrupts.
    pub fn endpoint_irqs(&self) -> impl Iterator<Item = (usize, bool)> + use<> {
        let on = self.gate & self.latch;
        (3..12).map(move |n| (ENDPOINT_IRQ + n, on >> (n - 1) & 1 == 1))
    }

    pub fn read_gate(&self, a: u32) -> u32 {
        if a == GATE { self.gate } else { self.latch }
    }

    pub fn write_gate(&mut self, a: u32, v: u32) {
        if a == GATE { self.gate = v } else { self.latch &= v }
    }

    pub fn read(&mut self, off: u32, size: u32) -> u32 {
        if let 0x1c0..0x1fc = off {
            let Some((packet, at)) = &mut self.eps[(off as usize - 0x1c0) / 4].received else { return 0 };
            let mut v = [0; 4];
            for b in &mut v[..size as usize] {
                *b = packet.get(*at).copied().unwrap_or(0);
                *at += 1;
            }
            return u32::from_le_bytes(v);
        }
        let v = self.read_word(off & !3) >> (8 * (off & 3));
        if size == 4 { v } else { v & ((1 << (8 * size)) - 1) }
    }

    fn read_word(&self, off: u32) -> u32 {
        match off {
            EVENTS => self.events,
            EP_EVENTS => self.endpoint_events(),
            0x70..0xe8 if off & 7 == 0 => self.eps[(off as usize - 0x70) / 8].received.as_ref().map_or(0, |r| r.0.len() as u32),
            0x100..0x178 => {
                let n = (off as usize - 0x100) / 8;
                let e = &self.eps[n];
                if off & 4 == 0 {
                    return e.control;
                }
                let (free, full) = if n == 0 { (EP0_IN_FREE, EP0_OUT_FULL) } else { (IN_FREE, OUT_FULL) };
                let free = if e.sent.is_none() && (n == 0 || self.sends(n)) { free } else { 0 };
                e.events | free | if e.received.is_some() { full } else { 0 }
            }
            _ => self.reg(off),
        }
    }

    pub fn write(&mut self, off: u32, size: u32, v: u32) {
        if let 0x180..0x1bc = off {
            // Bytes go in as they come, whichever part of the word they are written to.
            self.eps[(off as usize - 0x180) / 4].filling.extend(&v.to_le_bytes()[..size as usize]);
            return;
        }
        let v = if size == 4 {
            v
        } else {
            let shift = 8 * (off & 3);
            let mask = ((1 << (8 * size)) - 1) << shift;
            self.read_word(off & !3) & !mask | v << shift & mask
        };
        let off = off & !3;
        match off {
            CTRL if v & CTRL_RESET != 0 => {
                self.reset();
                self.regs[0] = v & !CTRL_RESET;
            }
            EVENTS => self.events &= v | 0x00ff_ffff,
            EP_EVENTS => {}
            IFACE_STATE => self.regs[off as usize / 4] &= v | !0x7f,
            0x100..0x178 => {
                let n = (off as usize - 0x100) / 8;
                if off & 4 == 0 {
                    let clear = if n == 0 { 0xc003 } else { 0x8001 };
                    self.eps[n].control = v & !clear;
                    if v & clear != 0 {
                        self.clear(n);
                    }
                } else {
                    self.write_status(n, v);
                }
            }
            _ => self.regs[off as usize / 4] = v,
        }
    }

    fn write_status(&mut self, n: usize, v: u32) {
        let (free, full, received) = if n == 0 { (EP0_IN_FREE, EP0_OUT_FULL, EP0_RECEIVED) } else { (IN_FREE, OUT_FULL, READY) };
        let sends = n == 0 || self.sends(n);
        let e = &mut self.eps[n];
        e.events &= v;
        // Neither driver clears an event after passing its buffer on, so that must clear it.
        if v & free != 0 && sends && e.sent.is_none() {
            e.sent = Some(std::mem::take(&mut e.filling));
            e.events &= !READY;
        }
        if v & full != 0 && e.received.take().is_some() {
            e.events &= !received;
        }
    }

    // What follows is the computer's side of the wire.

    fn bus_reset(&mut self) {
        self.events = self.events & 0xff00_0000 | BUS_RESET;
        self.regs[IFACE_STATE as usize / 4] = 0;
    }

    /// Bits 16 and 17 give the speed, and 0 is high speed.
    fn speed_known(&mut self) {
        self.events |= SPEED_KNOWN;
    }

    /// Requests the controller answers itself. v3.00 would refuse them if they got to it.
    fn answer_setup(&mut self, setup: &[u8; 8]) -> Option<Answer<()>> {
        let (value, index) = (setup[2] as u32, setup[4] as usize);
        match (setup[0], setup[1]) {
            (0x00, 5) => {}
            (0x00, 9) => {
                let known = value == 0 || (2..32).any(|n| {
                    let s = self.reg(TABLE + 4 * n);
                    s != 0 && s >> 7 & 15 == value
                });
                if !known {
                    return Some(Answer::Stall);
                }
                self.events = self.events & !(15 << 20) | value << 20 | CONFIGURED;
                self.regs[IFACE_STATE as usize / 4] &= 0x7f;
            }
            (0x01, 11) => {
                if index >= SETTING.len() || value >= field(self.reg(IFACE_COUNTS), COUNT[index]).max(1) {
                    return Some(Answer::Stall);
                }
                let (at, width) = SETTING[index];
                let state = &mut self.regs[IFACE_STATE as usize / 4];
                *state = *state & !(((1 << width) - 1) << at) | value << at | 1 << index;
            }
            _ => return None,
        }
        Some(Answer::Ack(()))
    }

    fn setup(&mut self, setup: [u8; 8]) {
        self.clear(0);
        let e = &mut self.eps[0];
        e.control &= !(1 << 2);
        e.received = Some((setup.to_vec(), 0));
        e.events |= EP0_RECEIVED;
        self.events |= SETUP;
    }

    fn stalled(&mut self, ep: usize) -> bool {
        let stalled = self.eps[ep].control >> (if ep == 0 { 2 } else { 1 }) & 1 == 1;
        if stalled && ep == 0 {
            self.eps[0].events |= EP0_STALLED;
        }
        stalled
    }

    /// The computer asks an endpoint for a packet.
    fn take(&mut self, ep: usize) -> Answer<Vec<u8>> {
        if self.stalled(ep) {
            return Answer::Stall;
        }
        if ep != 0 && self.slot(ep).is_none() {
            return Answer::Nak;
        }
        match self.eps[ep].sent.take() {
            Some(packet) => {
                self.raise(ep, READY);
                Answer::Ack(packet)
            }
            None => Answer::Nak,
        }
    }

    /// The computer sends an endpoint a packet.
    fn give(&mut self, ep: usize, packet: &[u8]) -> Answer<()> {
        if self.stalled(ep) {
            return Answer::Stall;
        }
        if self.eps[ep].received.is_some() || ep != 0 && self.slot(ep).is_none() {
            return Answer::Nak;
        }
        self.eps[ep].received = Some((packet.to_vec(), 0));
        self.raise(ep, if ep == 0 { EP0_RECEIVED } else { READY });
        Answer::Ack(())
    }

    /// Whether the computer has chosen a setting that has this endpoint.
    pub fn open(&self, ep: usize) -> bool {
        self.slot(ep).is_some()
    }

    pub fn poll(&mut self, now: u64, hz: u64) {
        let mut host = std::mem::take(&mut self.host);
        host.poll(self, now, hz);
        self.host = host;
    }
}
