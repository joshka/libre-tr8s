//! USB audio where it meets the DSPs. DSP5 stores 14 words a sample to bank 7, 0x1000, and
//! loads 8 from it, always in the same order. The bridge at 0x40080000 carries them to and from the
//! computer without the ARM cores. See docs/hardware.md.

use super::ext_in::ExtIn;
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
    /// What the computer plays, a frame for each sample run. With 2 channels only the first two arrive.
    pub play: VecDeque<[f32; FROM_COMPUTER]>,
    /// The same as it comes in while the machine runs, for when `play` is empty. It keeps up with machine
    /// time when only part of the samples are run.
    pub arriving: ExtIn<FROM_COMPUTER>,
}

impl Stream {
    /// Before the last DSP runs a sample, which is this one of machine time.
    pub fn before(&mut self, now: u64, port: &mut Port) {
        *port = Port::default();
        if self.from_computer > 0 {
            let frame = self.play.pop_front().unwrap_or_else(|| self.arriving.next(now));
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
        stream.before(0, &mut port);
        assert_eq!(std::array::from_fn::<f64, 10, _>(|_| port.load())[..4], [1.0, 1.0, 0.0, 0.0]);
        // One more than there is room for is dropped.
        (1..=15).for_each(|v| port.store(v as f64));
        stream.after(&port);
        assert_eq!(stream.received[0][..4], [1.0, 2.0, 0.0, 0.0]);
        // Nothing is left to play, and the next sample starts from the first word again.
        stream.to_computer = 14;
        stream.before(0, &mut port);
        assert_eq!(port.load(), 0.0);
        port.store(7.0);
        stream.after(&port);
        assert_eq!(stream.received[1][..2], [7.0, 0.0]);
        stream.to_computer = 0;
        stream.after(&port);
        assert_eq!(stream.received.len(), 2);
    }

    #[test]
    fn arriving_sound_stays_in_tune_when_half_the_samples_are_run() {
        let mut stream = Stream { from_computer: 8, ..Default::default() };
        let mut port = Port::default();
        let mut got = vec![];
        for ms in 0..1000u32 {
            stream.arriving.arrive((0..96).map(|i| std::array::from_fn(|c| (ms * 96 + i) as f32 + 1.0 + c as f32 / 16.0)));
            for i in 0..48 {
                stream.before((ms * 96 + 2 * i) as u64, &mut port);
                let frame: [f64; 8] = std::array::from_fn(|_| port.load());
                assert!(frame[0] == 0.0 || (1..8).all(|c| (frame[c] - frame[0] - c as f64 / 16.0).abs() < 0.05), "{frame:?}");
                got.push(frame[0]);
            }
        }
        let steps = got.windows(2).filter(|w| w[1] - w[0] == 1.0).count();
        assert!(steps > 40_000, "{steps}");
        // Up to 20 ms are kept ready and up to 20 more pile up before it jumps.
        assert!(got.last().unwrap() + 45.0 * 96.0 > 96_000.0, "{:?}", got.last());
    }
}
