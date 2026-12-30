//! What is plugged into EXT IN: a recording, or sound that arrives as the machine runs.
//!
//! DSP2 reads the pair once a sample from its bank 3, `0x60C0` and `0x60C1`, as DSP5 writes the outputs
//! to `0x6080` up. See docs/hardware.md. What a computer plays over USB arrives in the same way, on more
//! channels.

use super::SAMPLE_HZ;
use std::collections::VecDeque;
use std::sync::Arc;

pub type Frame<const N: usize = 2> = [f32; N];

/// The DSP that reads the sockets, and its bank 3 word for the left one. The right one is next.
pub const DSP: usize = 2;
pub const WORD: usize = 0xc0;

const MS: u64 = SAMPLE_HZ / 1000;
/// Samples a jump takes, so that it doesn't click.
const FADE: u64 = MS;
/// How far behind the sound may fall before it jumps. Live DSPs that run only part of their samples fall
/// behind all the time: what they do play stays in tune, and pieces are left out.
const SLACK: u64 = 20 * MS;
/// Arriving sound kept ready, as it comes in lumps, and the most kept while nobody takes any.
const KEEP: u64 = 20 * MS;
const MOST: usize = 1000 * MS as usize;

enum Source<const N: usize> {
    /// A recording that started at a sample of machine time, once or over and over.
    Clip { sound: Arc<Vec<Frame<N>>>, start: u64, again: bool },
    /// What has arrived, and the number of the first one kept.
    Arriving { kept: VecDeque<Frame<N>>, first: u64 },
}

impl<const N: usize> Source<N> {
    fn get(&self, i: u64) -> Option<Frame<N>> {
        match self {
            Source::Clip { sound, again: true, .. } => sound.get((i % sound.len().max(1) as u64) as usize),
            Source::Clip { sound, .. } => sound.get(i as usize),
            Source::Arriving { kept, first } => kept.get(i.checked_sub(*first)? as usize),
        }
        .copied()
    }

    /// Where to be at this sample of machine time.
    fn target(&self, now: u64) -> Option<u64> {
        match self {
            Source::Clip { start, .. } => now.checked_sub(*start),
            Source::Arriving { kept, first } => (kept.len() as u64 >= KEEP).then(|| first + kept.len() as u64 - KEEP),
        }
    }
}

pub struct ExtIn<const N: usize = 2> {
    source: Option<Source<N>>,
    /// The next sample to take, once there is one.
    at: Option<u64>,
    /// Where the last jump left from, and samples until it is done.
    leaving: Option<(u64, u64)>,
    /// The loudest lately, for a meter.
    pub peak: f32,
}

impl<const N: usize> Default for ExtIn<N> {
    fn default() -> Self {
        ExtIn { source: None, at: None, leaving: None, peak: 0.0 }
    }
}

impl<const N: usize> ExtIn<N> {
    pub fn plugged(&self) -> bool {
        self.source.is_some()
    }

    pub fn unplug(&mut self) {
        *self = ExtIn::default();
    }

    /// Starts a recording at 96 kHz, full scale being 1, at a sample of machine time.
    pub fn play(&mut self, sound: Arc<Vec<Frame<N>>>, start: u64, again: bool) {
        *self = ExtIn { source: Some(Source::Clip { sound, start, again }), ..ExtIn::default() };
    }

    /// Takes sound that just arrived, in place of any recording.
    pub fn arrive(&mut self, sound: impl IntoIterator<Item = Frame<N>>) {
        if !matches!(self.source, Some(Source::Arriving { .. })) {
            *self = ExtIn { source: Some(Source::Arriving { kept: VecDeque::new(), first: 0 }), ..ExtIn::default() };
        }
        let Some(Source::Arriving { kept, first }) = &mut self.source else { return };
        kept.extend(sound);
        let over = kept.len().saturating_sub(MOST);
        kept.drain(..over);
        *first += over as u64;
    }

    /// The sockets at the next sample the DSPs run, which is this one of machine time.
    pub fn next(&mut self, now: u64) -> Frame<N> {
        let Some(source) = &mut self.source else { return [0.0; N] };
        let target = source.target(now);
        let at = match (self.at, target) {
            (Some(at), Some(to)) if to > at + SLACK && self.leaving.is_none() => {
                self.leaving = Some((at, FADE));
                to
            }
            (Some(at), _) => at,
            (None, Some(to)) => to,
            (None, None) => return [0.0; N],
        };
        let mut v = source.get(at);
        if v.is_none() && matches!(source, Source::Arriving { .. }) {
            // Ran out: wait until enough is ready again.
            (self.at, self.leaving) = (None, None);
            return [0.0; N];
        }
        if let Some((from, left)) = self.leaving {
            let (old, new) = (source.get(from).unwrap_or([0.0; N]), v.unwrap_or([0.0; N]));
            let part = left as f32 / (FADE + 1) as f32;
            v = Some(std::array::from_fn(|c| new[c] + (old[c] - new[c]) * part));
            self.leaving = (left > 1).then_some((from + 1, left - 1));
        }
        self.at = Some(at + 1);
        if let Source::Arriving { kept, first } = source {
            let done = self.leaving.map_or(at + 1, |l| l.0.min(at + 1)).saturating_sub(*first) as usize;
            kept.drain(..done.min(kept.len()));
            *first += done as u64;
        }
        let v = v.unwrap_or([0.0; N]);
        self.peak = v.iter().fold(0.0f32, |m, v| m.max(v.abs())).max(self.peak * (1.0 - 1.0 / (300 * MS) as f32));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(from: u64, n: u64) -> impl Iterator<Item = Frame> {
        (from..from + n).map(|i| [i as f32, -(i as f32)])
    }

    #[test]
    fn a_recording_plays_from_its_start_to_its_end() {
        let sound = Arc::new(ramp(1, 100).collect());
        let mut input = ExtIn::<2>::default();
        input.play(Arc::clone(&sound), 50, false);
        let got: Vec<_> = (0..200).map(|now| input.next(now)[0]).collect();
        assert!(got[..50].iter().chain(&got[150..]).all(|&v| v == 0.0));
        assert!((0..100).all(|i| got[50 + i] == (i + 1) as f32));
        input.play(sound, 0, true);
        assert_eq!((0..201).map(|now| input.next(now)).last(), Some([1.0, -1.0]));
        input.unplug();
        assert_eq!(input.next(201), [0.0; 2]);
    }

    #[test]
    fn fewer_samples_leave_pieces_out_and_keep_the_rest_in_tune() {
        let mut input = ExtIn::<2>::default();
        input.play(Arc::new(ramp(0, 96_000).collect()), 0, false);
        // Every other sample of machine time.
        let got: Vec<_> = (0..48_000).map(|i| input.next(2 * i)[0]).collect();
        let steps = got.windows(2).filter(|w| w[1] - w[0] == 1.0).count();
        assert!(steps > 45_000, "{steps}");
        assert!(got.iter().enumerate().all(|(i, &v)| (2 * i) as f32 - v <= (SLACK + 2 * FADE) as f32));
        // No jump at once.
        assert!(got.windows(2).all(|w| (w[1] - w[0]).abs() < 40.0));
    }

    #[test]
    fn arriving_sound_waits_until_enough_is_ready_and_never_piles_up() {
        let mut input = ExtIn::<2>::default();
        input.arrive(ramp(1, KEEP - 1));
        assert_eq!(input.next(0), [0.0; 2]);
        input.arrive(ramp(KEEP, 1));
        assert_eq!((0..KEEP).map(|i| input.next(i)[0]).last(), Some(KEEP as f32));
        assert_eq!(input.next(0), [0.0; 2]);
        // Twice as fast as it is taken.
        for i in 0..200 {
            input.arrive(ramp(2 * i * MS, 2 * MS));
            (0..MS).for_each(|_| _ = input.next(0));
        }
        let Some(Source::Arriving { kept, .. }) = &input.source else { panic!() };
        assert!((kept.len() as u64) < KEEP + SLACK + 4 * MS, "{}", kept.len());
        input.arrive(ramp(0, 10 * MOST as u64));
        let Some(Source::Arriving { kept, .. }) = &input.source else { panic!() };
        assert_eq!(kept.len(), MOST);
    }
}
