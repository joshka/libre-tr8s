//! The recordings player: 176 voices that read the sample store at a rate a DSP sets and put what
//! they read on the first pair's bus.

use std::collections::HashMap;
use std::sync::Arc;

use super::exec::{Core, Shared};
use super::side::Words;
use super::word;
use crate::stand_ins::{Recording, make};

const VOICES: usize = 0xb0;
/// Four bytes a voice. Written with bit 31 set to start one, with 0 to stop it, and with a time in
/// bits 17 to 22 to fade it out.
const START: u32 = 0x411c_0000;
/// Where a voice's rate comes from, where it plays to, its level and its rate's scale.
const ROUTE: u32 = 0x411c_c000;
/// What it reads.
const WAVE: u32 = 0x4118_4000;
const ONE: f64 = (1 << 28) as f64;
/// How loud a recording comes out, and how far past its position a voice reads, in recorded samples.
/// Both measured on a TR-8S, to 0.0005 and 0.002.
const GAIN: f64 = 0.7655;
const AHEAD: f64 = 0.0815;
/// Samples a fade takes for each step of its time. The firmware only ever asks for 32, which a TR-8S fades
/// in a straight line over 32 ms.
const FADE: f64 = 96.0;

/// Bits of a voice's first word: compressed, one byte a sample, looping, and backwards.
const PACKED: u32 = 1 << 11;
const LOOPS: u32 = 1 << 8;
const BACKWARDS: u32 = 1 << 28;

struct Voice {
    n: usize,
    /// The byte offset it has got to; not a number once it was stopped.
    pos: f64,
    /// It plays a stand-in.
    made: bool,
    /// Compressed recordings are unpacked when they start.
    wave: Option<Arc<Unpacked>>,
    /// What a fade has left of it, and what each sample takes away.
    left: f64,
    fade: f64,
}

/// A compressed recording's samples, `from` being the byte of the sample store of the first.
struct Unpacked {
    from: i64,
    samples: Vec<f32>,
}

/// Unpacks bytes `from` to `to` of the sample store. Each byte is the step from one sample to the next,
/// shifted left by a number that 16 samples share. Those are in the first 32 KB of every megabyte, low
/// half first.
fn unpack(store: &[u8], from: i64, to: i64) -> Unpacked {
    let mut sum = 0i32;
    let samples = (from..=to)
        .map(|at| {
            let shifts = at & !0xf_ffff | (at & 0xf_ffff) >> 5;
            let byte = |at: i64| usize::try_from(at).ok().and_then(|at| store.get(at)).copied().unwrap_or(0);
            let shift = byte(shifts) >> (at >> 2 & 4) & 15;
            sum = sum.wrapping_add((byte(at) as i8 as i32) << shift);
            sum as f32 / 32768.0
        })
        .collect();
    Unpacked { from, samples }
}

#[derive(Default)]
pub struct Player {
    playing: Vec<Voice>,
    /// Every compressed recording played so far, by its first and last byte.
    unpacked: HashMap<(i64, i64), Arc<Unpacked>>,
    /// Voices started, how many of them play a stand-in, and how many nothing, as the recording isn't in
    /// what is known of the sample store.
    pub started: u64,
    pub stood_in: u64,
    pub missing: u64,
    /// A part of the sample store that isn't known, though what follows it is.
    pub gap: std::ops::Range<usize>,
    stand_ins: StandIns,
}

/// Made-up recordings by the byte of the sample store they start at.
type StandIns = HashMap<i64, Arc<Unpacked>>;

impl Player {
    /// Plays these instead of silence. `store` is how much of the sample store is known.
    pub fn stand_in(&mut self, recordings: &[Recording], store: usize) {
        self.stand_ins.clear();
        for r in recordings.iter().filter(|r| r.end >= store || self.gap.contains(&r.end)) {
            let from = r.start as i64;
            self.stand_ins.entry(from).or_insert_with(|| {
                Arc::new(Unpacked { from, samples: make(r).iter().map(|&v| v as f32 / 32768.0).collect() })
            });
        }
    }

    pub fn write(&mut self, mem: &Words, store: usize, a: u32, v: u32) {
        let voice = a.wrapping_sub(START) as usize / 4;
        if a < START || voice >= VOICES {
            return;
        }
        let fade = v >> 17 & 0x3f;
        if fade != 0 {
            // A retrigger does this to the layer before. A voice that has already ended stays silent.
            if let Some(p) = self.playing.iter_mut().find(|p| p.n == voice) {
                p.fade = 1.0 / (FADE * fade as f64);
            }
            return;
        }
        let playing = self.playing.iter().position(|p| p.n == voice).map(|i| self.playing.swap_remove(i));
        if v >> 31 == 1 {
            let wave = &mem.eight(word(WAVE) + 8 * voice);
            self.started += 1;
            let wave_start = wave[2];
            let end = at(wave, wave[4]);
            let lacking = end >= store as i64 || usize::try_from(end).is_ok_and(|end| self.gap.contains(&end));
            let made = lacking && self.stand_ins.contains_key(&at(wave, wave[2]));
            self.stood_in += made as u64;
            self.missing += (lacking && !made) as u64;
            let wave = made.then(|| self.stand_ins[&at(wave, wave[2])].clone());
            self.playing.push(Voice { n: voice, pos: offset(wave_start), made, wave, left: 1.0, fade: 0.0 });
        } else if playing.is_some() {
            // One more sample, to leave silence on the bus.
            self.playing.push(Voice { n: voice, pos: f64::NAN, made: false, wave: None, left: 0.0, fade: 0.0 });
        }
    }

    /// Plays one sample of every voice onto the bus.
    pub fn sample(&mut self, mem: &Words, store: &[u8], cores: &[Core], shared: &mut [Shared]) {
        let unpacked = &mut self.unpacked;
        // The notes of a chord play to the same word, and add up.
        let to = |n: usize| (mem.get(word(ROUTE) + 8 * n + 3) >> 8 & 0x3ff) as usize;
        for shared in &mut shared[..2] {
            for voice in &self.playing {
                shared.bus[to(voice.n)] = 0.0;
            }
        }
        self.playing.retain_mut(|Voice { n, pos, made, wave: samples, left, fade }| {
            let wave = &mem.eight(word(WAVE) + 8 * *n);
            let route = &mem.eight(word(ROUTE) + 8 * *n);
            let packed = *made || wave[0] & PACKED != 0;
            if packed && samples.is_none() && !pos.is_nan() {
                let ends = [2, 3, 4].map(|i| at(wave, wave[i]));
                let (from, to) = (*ends.iter().min().unwrap(), *ends.iter().max().unwrap());
                // Nothing is longer than the store, whatever the registers hold.
                let to = to.min(store.len() as i64);
                *samples = Some(unpacked.entry((from, to)).or_insert_with(|| Arc::new(unpack(store, from.max(0), to))).clone());
            }
            let size = if packed { 1.0 } else { 2.0 };
            let (end, step) = (offset(wave[4]), size * rate(route[1], cores) * (route[6] as i32) as f64 / ONE);
            let step = if wave[0] & BACKWARDS != 0 { -step } else { step };
            // Backwards it is negative, which takes the steps of a compressed recording away again. Ours are
            // added up beforehand.
            let level = (route[4] as i32).unsigned_abs() as f64 / ONE;
            let done = if step < 0.0 { *pos < end } else { *pos > end };
            let loops = wave[0] & LOOPS != 0;
            if done && loops {
                *pos += offset(wave[3]) - end;
            }
            let playing = !pos.is_nan() && *left > 0.0 && (loops || !done);
            let value = if playing {
                let pos = *pos / size + AHEAD;
                let first = pos.floor();
                let read = |i: f64| {
                    let at = at(wave, 0) + (size * i) as i64;
                    if let Some(w) = &*samples {
                        return usize::try_from(at - w.from).ok().and_then(|i| w.samples.get(i)).map_or(0.0, |&v| v as f64);
                    }
                    let word = usize::try_from(at).ok().and_then(|at| store.get(at..at + 2));
                    word.map_or(0.0, |b| i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0)
                };
                let around = [-1.0, 0.0, 1.0, 2.0].map(|i| read(first + i));
                smooth(around, pos - first) * GAIN * level * *left
            } else {
                0.0
            };
            for shared in &mut shared[..2] {
                shared.bus[to(*n)] += value;
            }
            *pos += step;
            *left -= *fade;
            playing
        });
    }
}

/// A point between the middle two of four recorded samples, on a cubic B-spline.
fn smooth([a, b, c, d]: [f64; 4], x: f64) -> f64 {
    let y = 1.0 - x;
    let outer = |x: f64| x * x * x / 6.0;
    let inner = |x: f64| 2.0 / 3.0 - x * x + x * x * x / 2.0;
    a * outer(y) + b * inner(x) + c * inner(y) + d * outer(x)
}

/// An offset register: 24 bits of bytes and 8 of fraction.
fn offset(v: u32) -> f64 {
    v as i32 as f64 / 256.0
}

/// The byte of the sample store an offset register points at.
fn at(wave: &[u32], v: u32) -> i64 {
    wave[1].wrapping_sub(crate::io::nor::BASE) as i32 as i64 + (v as i32 >> 8) as i64
}

/// Recorded samples per sample, to 18 bits of fraction. Only rates that come from a DSP's bank 6 are
/// understood.
fn rate(source: u32, cores: &[Core]) -> f64 {
    let word = source as usize >> 8;
    let rate = if word < 0x1000 { cores[word >> 11].params[word & 0x7ff] } else { 0.0 };
    (rate * 262_144.0).trunc() / 262_144.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_samples_add_up_their_steps() {
        let mut store = vec![0u8; 0x10_9000];
        // The shifts of bytes 0x108000 to 0x10800F and 0x108010 to 0x10801F: 2, then 5.
        store[0x10_0400] = 0x52;
        store[0x10_800e..0x10_8012].copy_from_slice(&[3, 0xff, 1, 0xfe]);
        let w = unpack(&store, 0x10_800e, 0x10_8012);
        let steps: Vec<i32> = w.samples.iter().map(|v| (v * 32768.0) as i32).collect();
        assert_eq!(steps, [12, 8, 40, -24, -24]);
    }

    #[test]
    fn the_curve_between_samples_adds_nothing() {
        for x in [0.0, 0.25, 0.5, 0.9] {
            assert!((smooth([1.0; 4], x) - 1.0).abs() < 1e-12);
            // A straight line stays one.
            assert!((smooth([-1.0, 0.0, 1.0, 2.0], x) - x).abs() < 1e-12);
        }
        assert!((smooth([0.0, 1.0, 0.0, 0.0], 0.0) - 2.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn a_fade_ends_a_voice_and_starts_none() {
        let mut player = Player::default();
        let mem = Words::new(word(ROUTE) + 8 * VOICES);
        let fade = 0x8440_1000;
        player.write(&mem, 0, START, fade);
        assert!(player.playing.is_empty());
        player.write(&mem, 0, START, 0x8400_1000);
        player.write(&mem, 0, START, fade);
        assert_eq!(player.playing.len(), 1);
        assert_eq!(player.playing[0].fade, 1.0 / 3072.0);
    }

    #[test]
    fn a_chords_notes_add_up() {
        let mem = Words::new(word(ROUTE) + 8 * VOICES);
        let store: Vec<u8> = [0x00, 0x20].repeat(64);
        for n in 0..4 {
            mem.set(word(WAVE) + 8 * n + 1, crate::io::nor::BASE);
            mem.set(word(WAVE) + 8 * n + 2, 16 << 8);
            mem.set(word(WAVE) + 8 * n + 4, 100 << 8);
            mem.set(word(ROUTE) + 8 * n + 1, 0x10_0000);
            mem.set(word(ROUTE) + 8 * n + 3, 0x4000_1800);
            mem.set(word(ROUTE) + 8 * n + 4, 1 << 28);
        }
        let play = |notes: u32| {
            let (mut player, mut shared) = (Player::default(), [Shared::new(), Shared::new()]);
            (0..notes).for_each(|n| player.write(&mem, store.len(), START + 4 * n, 1 << 31));
            // Twice, as nothing may carry over from the sample before.
            (0..2).for_each(|_| player.sample(&mem, &store, &[], &mut shared));
            shared[1].bus[0x18]
        };
        assert!((play(1) - GAIN / 4.0).abs() < 1e-9);
        assert!((play(4) - GAIN).abs() < 1e-9);
    }
}
