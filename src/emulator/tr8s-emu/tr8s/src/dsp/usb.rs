//! USB audio where it meets the DSPs. DSP5 stores 14 words a sample to bank 7, 0x1000, and
//! loads 8 from it, always in the same order. The bridge at 0x40080000 carries them to and from the
//! computer without the ARM cores. See docs/hardware.md.

use std::cell::Cell;
use std::collections::VecDeque;

/// The port's address in bank 7.
pub const PORT: usize = 0x1000;
pub const TO_COMPUTER: usize = 14;
pub const FROM_COMPUTER: usize = 8;
/// What the channels to the computer carry when `USB Audio` is INDIV. At ASGN, the third to the
/// eighth are ASSIGN OUT 1 to 6 and the rest are silent.
pub const CHANNELS: [&str; TO_COMPUTER] =
    ["MIX L", "MIX R", "BD", "SD", "LT", "MT", "HT", "RS", "HC", "CH", "OH", "CC", "RC", "EXT IN"];

/// Where the firmware tells DSP5 what the third channel to the computer carries, and the number that
/// stands for ASSIGN OUT 1 there.
pub const THIRD: u32 = 0x4112_82e8;
pub const ASSIGN_OUT_1: u32 = 181;

/// One sample's words, as the program takes them.
#[derive(Default)]
pub struct Port {
    pub sent: [f32; TO_COMPUTER],
    stored: usize,
    given: [f32; FROM_COMPUTER],
    loaded: Cell<usize>,
}

impl Port {
    pub fn store(&mut self, v: f64) {
        if let Some(word) = self.sent.get_mut(self.stored) {
            *word = v as f32;
        }
        self.stored += 1;
    }

    pub fn load(&self) -> f64 {
        let n = self.loaded.replace(self.loaded.get() + 1);
        self.given.get(n).copied().unwrap_or(0.0) as f64
    }
}

/// The computer's end.
#[derive(Default)]
pub struct Stream {
    /// How many channels are on their way to the computer and from it: 14 or 2 and 8 or 2, or 0
    /// while the computer or the firmware has that direction off.
    pub to_computer: usize,
    pub from_computer: usize,
    /// Whether to keep what the computer receives.
    pub record: bool,
    /// A frame for each sample. With 2 channels the others stay 0.
    pub received: Vec<[f32; TO_COMPUTER]>,
    /// What the computer plays, a frame for each sample. With 2 channels only the first two arrive.
    pub play: VecDeque<[f32; FROM_COMPUTER]>,
}

impl Stream {
    /// Before the last DSP runs a sample.
    pub fn before(&mut self, port: &mut Port) {
        *port = Port::default();
        if self.from_computer > 0 {
            let frame = self.play.pop_front().unwrap_or_default();
            let n = self.from_computer.min(FROM_COMPUTER);
            port.given[..n].copy_from_slice(&frame[..n]);
        }
    }

    /// After it has.
    pub fn after(&mut self, port: &Port) {
        if self.record && self.to_computer > 0 {
            let mut frame = [0.0; TO_COMPUTER];
            let n = self.to_computer.min(TO_COMPUTER);
            frame[..n].copy_from_slice(&port.sent[..n]);
            self.received.push(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_their_order_and_a_stereo_stream_takes_the_first_two() {
        let mut stream = Stream { to_computer: 2, from_computer: 2, record: true, ..Default::default() };
        stream.play.push_back([1.0; FROM_COMPUTER]);
        let mut port = Port::default();
        stream.before(&mut port);
        assert_eq!(std::array::from_fn::<f64, 10, _>(|_| port.load())[..4], [1.0, 1.0, 0.0, 0.0]);
        // One more than there is room for is dropped.
        (1..=15).for_each(|v| port.store(v as f64));
        stream.after(&port);
        assert_eq!(stream.received[0][..4], [1.0, 2.0, 0.0, 0.0]);
        // Nothing is left to play, and the next sample starts from the first word again.
        stream.to_computer = 14;
        stream.before(&mut port);
        assert_eq!(port.load(), 0.0);
        port.store(7.0);
        stream.after(&port);
        assert_eq!(stream.received[1][..2], [7.0, 0.0]);
        stream.to_computer = 0;
        stream.after(&port);
        assert_eq!(stream.received.len(), 2);
    }
}
