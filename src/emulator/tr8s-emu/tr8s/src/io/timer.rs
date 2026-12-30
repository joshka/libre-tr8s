//! The timer at 0x40024000, which v3.00 uses for the pauses in starting USB: +0 count, +8 control,
//! +0xC acknowledge. The layout is an Arm SP804's, and it counts at half the CPU clock. Only the one-shot use is modelled.

pub const BASE: u32 = 0x4002_4000;
pub const IRQ: usize = 11;
const ON: u32 = 1 << 7;
const INTERRUPT: u32 = 1 << 5;

#[derive(Default)]
pub struct Timer {
    load: u32,
    control: u32,
    due: Option<u64>,
    fired: bool,
}

impl Timer {
    pub fn read(&self, off: u32) -> u32 {
        match off {
            0x0 => self.load,
            0x8 => self.control,
            0x10 => self.fired as u32,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) {
        match off {
            0x0 => self.load = v,
            0x8 => self.control = v,
            0xc => self.fired = false,
            _ => return,
        }
        if off != 0xc {
            self.due = (self.control & ON != 0).then(|| now + 2 * self.load as u64);
        }
    }

    pub fn poll(&mut self, now: u64) {
        if self.due.is_some_and(|d| now >= d) {
            self.due = None;
            self.fired = true;
        }
    }

    pub fn next_event(&self) -> u64 {
        self.due.unwrap_or(u64::MAX)
    }

    pub fn interrupt(&self) -> bool {
        self.fired && self.control & INTERRUPT != 0
    }
}
