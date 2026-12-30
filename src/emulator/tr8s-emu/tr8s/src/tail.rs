//! Fades what still sounds after STOP when live sound ran fewer samples than time passed.
//!
//! Reverbs and decays count samples, so at half the samples they last twice as long. While the pattern
//! plays that is hard to hear, but once it has stopped they hang on. This makes up for it by the samples
//! that were left out: if none were, nothing changes.

use crate::dsp::SAMPLE_HZ;
use crate::front::{button_led, START};
use crate::machine::Machine;

/// For each second of samples left out. Less than most sounds lose in that time, so that a long
/// reverb isn't cut short.
const DB: f32 = 30.0;
/// What may be left out before it starts: a tenth of a second.
const SPARE: u64 = SAMPLE_HZ / 10;
/// START blinks while the pattern is stopped, lit for 250 ms at a time at any tempo. Lit for longer, it plays.
const BLINK: u64 = SAMPLE_HZ * 3 / 10;

#[derive(Default)]
pub struct Tail {
    /// When START's light was last dark, if it ever was after being lit. Until then we can't tell.
    dark: Option<u64>,
    lit: bool,
    /// Samples left out since STOP or the last note.
    lag: u64,
    /// How much of the level is taken away, 0 to 1.
    less: f32,
}

impl Tail {
    /// To be called after each step that made `made` samples in the time of `due`. Gives the gains at the
    /// step's start and end, for [`fade`].
    pub fn step(&mut self, m: &Machine, made: usize, due: usize) -> [f32; 2] {
        let audio = &m.bus.io.dsp.audio;
        let lit = button_led(START).is_some_and(|led| m.light(led) != [0; 3]);
        self.lit |= lit;
        if self.lit && !lit {
            self.dark = Some(audio.at);
        }
        let stopped = self.dark.is_some_and(|at| audio.at - at < BLINK);
        // What comes in from outside goes on, whatever the pattern does.
        let fed = audio.ext_in.plugged() || audio.usb.from_computer > 0;
        self.follow(stopped && !fed && !audio.note(), made, due)
    }

    fn follow(&mut self, may: bool, made: usize, due: usize) -> [f32; 2] {
        self.lag = if may { self.lag + due.saturating_sub(made) as u64 } else { 0 };
        let from = 1.0 - self.less;
        let over = self.lag.saturating_sub(SPARE) as f32 / SAMPLE_HZ as f32;
        let to = 10f32.powf(-DB * over / 20.0);
        self.less = 1.0 - to;
        [from, 1.0 - self.less]
    }
}

/// Takes the level from one gain to the other over this sound.
pub fn fade<const N: usize>(sound: &mut [[f32; N]], [from, to]: [f32; 2]) {
    if (from, to) == (1.0, 1.0) {
        return;
    }
    let step = (to - from) / sound.len() as f32;
    for (i, s) in sound.iter_mut().enumerate() {
        let gain = from + step * (i + 1) as f32;
        s.iter_mut().for_each(|v| *v *= gain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_left_out_counts() {
        let mut tail = Tail::default();
        for _ in 0..10_000 {
            assert_eq!(tail.follow(true, 96, 96), [1.0; 2]);
        }
        for _ in 0..10_000 {
            assert_eq!(tail.follow(false, 48, 96), [1.0; 2]);
        }
        // Half the samples for 2.2 s leaves out 1.1 s, a tenth of which is free.
        let last = (0..2200).map(|_| tail.follow(true, 48, 96)).last().unwrap();
        assert!((20.0 * last[1].log10() + DB).abs() < 0.01, "{last:?}");
        // A note brings the level back within the step.
        assert_eq!(tail.follow(false, 96, 96), [last[1], 1.0]);
        assert_eq!(tail.follow(true, 96, 96), [1.0; 2]);
    }

    #[test]
    fn a_fade_has_no_steps() {
        let mut sound = [[1.0f32, -1.0]; 96];
        fade(&mut sound, [0.0, 1.0]);
        assert!(sound[0][0] < 0.02 && sound[95] == [1.0, -1.0]);
        assert!(sound.windows(2).all(|w| (w[1][0] - w[0][0]).abs() < 0.02));
    }
}
