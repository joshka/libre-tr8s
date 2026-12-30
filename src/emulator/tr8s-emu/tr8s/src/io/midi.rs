//! A clock on the wire to MIDI IN, like that of a sequencer set as master.

#[derive(Default)]
pub struct Clock {
    /// Cycles from one 0xF8 to the next, 24 to a beat; none while it's off.
    period: Option<f64>,
    due: f64,
}

impl Clock {
    pub fn set(&mut self, bpm: f64, now: u64, cpu_hz: u64) {
        let was_off = self.period.is_none();
        self.period = (bpm > 0.0).then(|| cpu_hz as f64 * 60.0 / bpm / 24.0);
        if was_off {
            self.due = now as f64;
        }
    }

    /// Whether the next clock starts now.
    pub fn tick(&mut self, now: u64) -> bool {
        let Some(period) = self.period.filter(|_| now as f64 >= self.due) else { return false };
        self.due += period;
        true
    }

    pub fn next_event(&self) -> u64 {
        self.period.map_or(u64::MAX, |_| self.due.ceil() as u64)
    }
}
