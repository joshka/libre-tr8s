//! The timer that clocks the sequencer, at 0x40025080: +0 period, +8 control, +0x10 interrupt.
//!
//! It counts at half the CPU clock: the firmware loads (hz / 2) * 60 / bpm / 24, one MIDI clock.
//! Each interrupt is acknowledged and loads the next period.
//! Starting the sequencer sets then clears control bit 6, which begins a new period.

pub const BASE: u32 = 0x4002_5080;
pub const IRQ: usize = 163;
const RUN: u32 = 1 << 4;
const HOLD: u32 = 1 << 6;
const INTERRUPT: u32 = 1 << 14;

#[derive(Default)]
#[cfg_attr(feature = "probe", derive(Clone))]
pub struct Tempo {
    period: u32,
    control: u32,
    status: u32,
    pending: bool,
    due: Option<u64>,
    pub ticks: u64,
}

impl Tempo {
    fn cycles(&self) -> u64 {
        2 * (self.period as u64).max(1)
    }

    pub fn read(&self, off: u32) -> u32 {
        match off {
            0x00 => self.period,
            0x08 => self.control,
            0x10 => self.status,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, v: u32, now: u64) {
        match off {
            0x00 => self.period = v,
            0x08 => {
                let ran = self.due.is_some();
                self.control = v;
                if v & HOLD != 0 || v & RUN == 0 {
                    self.due = None;
                } else if !ran {
                    self.due = Some(now + self.cycles());
                }
            }
            0x10 => {
                self.status = v;
                self.pending = false;
            }
            _ => {}
        }
    }

    pub fn poll(&mut self, now: u64) {
        if let Some(d) = self.due.filter(|&d| now >= d) {
            self.ticks += 1;
            self.pending = true;
            self.due = Some(d + self.cycles());
        }
    }

    pub fn next_event(&self) -> u64 {
        self.due.unwrap_or(u64::MAX)
    }

    pub fn interrupt(&self) -> bool {
        self.pending && self.status & INTERRUPT != 0
    }
}
