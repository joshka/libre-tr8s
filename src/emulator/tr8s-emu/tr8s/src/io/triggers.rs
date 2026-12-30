//! Pulses on the jacks that can send triggers.
//!
//! TRIGGER OUT is a pin of the main processor, low while the trigger track holds a note.
//! An ASSIGN OUT set to TRIGGER is still an audio output: the DSPs send full scale to it for 4 ms, in
//! place of the drums. See docs/hardware.md.

pub const JACKS: [&str; 7] = ["TRIGGER OUT", "ASSIGN OUT 1", "ASSIGN OUT 2", "ASSIGN OUT 3", "ASSIGN OUT 4", "ASSIGN OUT 5", "ASSIGN OUT 6"];
/// GPIO word whose bit 20 drives TRIGGER OUT.
pub const PORT: u32 = 0x4002_6218;
const PIN: u32 = 1 << 20;
/// What counts as a pulse rather than sound: 1 ms or more at full scale. This rule is ours. The
/// firmware's pulses are 4 ms at exactly 1, and its drums stay far below that.
const FULL: f32 = 0.999;
const SHORTEST: u64 = crate::dsp::SAMPLE_HZ / 1000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pulse {
    /// Index into `JACKS`.
    pub jack: usize,
    /// When it began, in CPU cycles since power-on.
    pub start: u64,
    /// How long it lasted, in CPU cycles.
    pub length: u64,
}

/// The TRIGGER OUT pin.
#[derive(Default)]
pub struct Pin {
    start: Option<u64>,
    /// Finished pulses, until someone takes them.
    pub pulses: Vec<Pulse>,
}

impl Pin {
    /// The port changed. The first rise, as the firmware sets the pin up, ends no pulse.
    pub fn write(&mut self, before: u32, after: u32, now: u64) {
        match (before & PIN != 0, after & PIN != 0) {
            (true, false) => self.start = Some(now),
            (false, true) => {
                if let Some(start) = self.start.take() {
                    self.pulses.push(Pulse { jack: 0, start, length: now - start });
                }
            }
            _ => {}
        }
    }
}

/// The six ASSIGN OUT jacks, as the last DSP feeds them.
#[derive(Default)]
pub struct Assign {
    /// For each jack at full scale: since which sample, and for how many the DSPs have run.
    high: [(u64, u64); 6],
    pub pulses: Vec<Pulse>,
}

impl Assign {
    /// One sample for each jack. The length counts samples run, which is what the program counts;
    /// live sound may skip some.
    pub fn sample(&mut self, at: u64, jacks: &[f32], cycles_per_sample: u64) {
        for (n, (&v, high)) in jacks.iter().zip(&mut self.high).enumerate() {
            if v >= FULL {
                if high.1 == 0 {
                    high.0 = at;
                }
                high.1 += 1;
            } else if high.1 != 0 {
                let (start, samples) = std::mem::take(high);
                if samples >= SHORTEST {
                    self.pulses.push(Pulse { jack: n + 1, start: start * cycles_per_sample, length: samples * cycles_per_sample });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_the_pin_up_is_not_a_pulse() {
        let mut pin = Pin::default();
        pin.write(0, PIN, 10);
        assert_eq!(pin.pulses, []);
        // Other bits of the port don't matter.
        pin.write(PIN, PIN | 1, 20);
        pin.write(PIN | 1, 1, 100);
        pin.write(1, 0, 120);
        pin.write(0, PIN, 150);
        assert_eq!(pin.pulses, [Pulse { jack: 0, start: 100, length: 50 }]);
    }

    #[test]
    fn a_loud_peak_is_not_a_pulse() {
        let mut out = Assign::default();
        for at in 0..1000 {
            let pulse = if (100..484).contains(&at) { 1.0 } else { 0.0 };
            let peak = if (100..150).contains(&at) { 1.0 } else { 0.5 };
            out.sample(at, &[0.0, peak, 0.0, pulse, 0.0, 0.0], 10);
        }
        assert_eq!(out.pulses, [Pulse { jack: 4, start: 1000, length: 3840 }]);
    }
}
