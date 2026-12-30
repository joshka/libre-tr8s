//! Fills out live sound when the DSPs ran fewer samples than time passed.
//!
//! Notes start on time and keep their pitch; what comes after is made longer by repeating short
//! pieces that fit onto themselves. The more is missing, the rougher it gets.

/// Samples a change of place takes, and so the delay when nothing is missing: 1 ms.
const FADE: usize = 96;
/// Shortest and longest piece repeated: 3 and 12 ms.
const SHORT: usize = 288;
const LONG: usize = 1152;
const KEPT: usize = 4 * LONG;
/// Quieter than this never counts as a new note.
const FLOOR: f32 = 1e-4;

/// For any number of channels, which stay together. The first two are the mix, by which it chooses
/// what fits.
pub struct Stretch<const N: usize> {
    kept: Vec<[f32; N]>,
    /// Where we are in `kept`.
    at: usize,
    /// Where the last change of place left from, and samples until it is done.
    leaving: Option<(usize, usize)>,
    /// Where the last note started, so that it isn't heard twice.
    note: usize,
    loud: f32,
}

impl<const N: usize> Default for Stretch<N> {
    fn default() -> Self {
        Stretch { kept: vec![[0.0; N]; KEPT], at: KEPT - FADE - 1, leaving: None, note: 0, loud: 0.0 }
    }
}

impl<const N: usize> Stretch<N> {
    /// Takes what the DSPs made of the last `due` samples and adds exactly `due` to `out`.
    pub fn fill(&mut self, made: &[[f32; N]], due: usize, out: &mut Vec<[f32; N]>) {
        if self.kept.len() > 2 * KEPT {
            let drop = self.at.saturating_sub(KEPT).min(self.leaving.map_or(usize::MAX, |l| l.0));
            self.kept.drain(..drop);
            self.at -= drop;
            self.note = self.note.saturating_sub(drop);
            self.leaving = self.leaving.map(|(from, left)| (from - drop, left));
        }
        let start = self.kept.len();
        self.kept.extend_from_slice(made);
        let peak = made.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
        if peak > 2.0 * self.loud + FLOOR {
            self.note = start;
            // Leave room for this change of place and the next.
            let to = start.min(self.kept.len() - 2 * FADE - 1);
            if to > self.at + FADE && self.leaving.is_none() {
                self.go(to);
            }
        }
        self.loud = peak.max(self.loud * 0.95);
        if due > 0 && made.len() >= due && self.leaving.is_none() {
            // Nothing missing now, so shed the delay that repeating has left.
            let spare = (self.kept.len() - self.at).saturating_sub(due + 2 * FADE + 1);
            if spare >= SHORT {
                self.go(self.at + self.fit(SHORT..=spare, |by| self.at + by));
            }
        }
        for _ in 0..due {
            if self.leaving.is_none() && self.at + FADE >= self.kept.len() {
                let since = self.at.saturating_sub(self.note).clamp(FADE, LONG);
                self.go(self.at - self.fit(SHORT.min(since)..=since.max(SHORT), |by| self.at - by));
            }
            let mut v = self.kept[self.at];
            if let Some((from, left)) = self.leaving {
                let old = left as f32 / FADE as f32;
                for (v, was) in v.iter_mut().zip(self.kept[from]) {
                    *v += (was - *v) * old;
                }
                self.leaving = (left > 1).then_some((from + 1, left - 1));
            }
            self.at += 1;
            out.push(v);
        }
    }

    fn go(&mut self, to: usize) {
        self.leaving = Some((self.at, FADE));
        self.at = to;
    }

    /// The distance at which the sound is most like it is here.
    fn fit(&self, by: std::ops::RangeInclusive<usize>, place: impl Fn(usize) -> usize) -> usize {
        let apart = |by: usize| {
            let there = place(by);
            (0..FADE).step_by(3).map(|i| {
                let (a, b) = (self.kept[self.at + i], self.kept[there + i]);
                (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
            }).sum::<f32>()
        };
        by.step_by(3).map(|by| (apart(by), by)).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(n: usize) -> [f32; 2] {
        [(n as f32 * std::f32::consts::TAU * 200.0 / 96_000.0).sin() * 0.1; 2]
    }

    #[test]
    fn nothing_missing_changes_nothing() {
        let (mut s, mut out) = (Stretch::default(), vec![]);
        let sound: Vec<_> = (0..9600).map(tone).collect();
        sound.chunks(96).for_each(|c| s.fill(c, 96, &mut out));
        assert!(out[FADE + 1..] == sound[..9600 - FADE - 1]);
    }

    #[test]
    fn more_channels_stay_together() {
        let (mut two, mut four) = (Stretch::default(), Stretch::default());
        let (mut out, mut wide) = (vec![], vec![]);
        for ms in 0..200 {
            let made: Vec<_> = (48 * ms..48 * (ms + 1)).map(tone).collect();
            two.fill(&made, 96, &mut out);
            let made: Vec<_> = made.iter().map(|v| [v[0], v[1], v[0] / 2.0, -v[1]]).collect();
            four.fill(&made, 96, &mut wide);
        }
        for (a, b) in out.iter().zip(&wide) {
            assert!(a[..] == b[..2] && (b[2] - a[0] / 2.0).abs() < 1e-6 && (b[3] + a[1]).abs() < 1e-6, "{a:?} {b:?}");
        }
    }

    #[test]
    fn half_the_samples_keep_pitch_and_level() {
        let (mut s, mut out) = (Stretch::default(), vec![]);
        let sound: Vec<_> = (0..48_000).map(tone).collect();
        sound.chunks(48).for_each(|c| s.fill(c, 96, &mut out));
        assert_eq!(out.len(), 96_000);
        let rises = out[9600..].windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0).count();
        assert!((175..=185).contains(&rises), "{rises} periods in 0.9 s, not 180");
        for part in out[9600..].chunks(960) {
            let peak = part.iter().fold(0.0f32, |m, v| m.max(v[0]));
            assert!((0.08..0.101).contains(&peak), "{peak}");
        }
    }

    #[test]
    fn any_mix_of_lengths_is_filled_out() {
        let (mut s, mut out, mut due) = (Stretch::default(), vec![], 0);
        let mut seed = 1u32;
        let mut next = |below: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % below
        };
        for _ in 0..20_000 {
            let n = [0, 1, 30, 96, 300][next(5) as usize];
            let made: Vec<_> = (0..n * next(5) / 4).map(|_| [next(1000) as f32 / 1000.0; 2]).collect();
            s.fill(&made, n as usize, &mut out);
            due += n as usize;
        }
        assert_eq!(out.len(), due);
    }

    #[test]
    fn a_note_is_heard_at_once_and_only_once() {
        let (mut s, mut out) = (Stretch::default(), vec![]);
        // A quarter of the samples; the click comes in the 200th millisecond.
        for ms in 0..400 {
            let made: Vec<_> = (0..24).map(|n| if ms == 200 && n < 8 { [0.5; 2] } else { [0.0; 2] }).collect();
            s.fill(&made, 96, &mut out);
        }
        let loud: Vec<_> = (0..out.len()).filter(|&i| out[i][0] > 0.2).collect();
        assert!((19_200..19_200 + 2 * 96 + 8).contains(&loud[0]), "{}", loud[0]);
        assert!(loud[loud.len() - 1] - loud[0] < 960, "heard again {} samples on", loud[loud.len() - 1] - loud[0]);
    }
}
