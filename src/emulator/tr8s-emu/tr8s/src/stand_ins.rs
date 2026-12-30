//! Made-up sounds for recordings the sample store dump lacks.
//!
//! The firmware says where each recording starts, loops and ends, how fast it plays, and the name and
//! category of its tone. From those this makes a sound that fits: right length, loop and rough
//! character. Nothing here comes from Roland's recordings, so none of it sounds like them.

use std::f64::consts::TAU;

pub struct Recording {
    /// Bytes of the sample store, one a sample: the first, where the loop starts, and the last.
    pub start: usize,
    pub again: usize,
    pub end: usize,
    pub loops: bool,
    /// Samples per second the firmware plays it at.
    pub rate: f64,
    pub name: String,
    /// The firmware's category for the tone, 1 for bass drums to 19 for chords.
    pub kind: u8,
}

/// A row of the firmware's table in RAM: start, loop, end, level, flags, rate, one.
const ROW: usize = 28;
/// A tone's name in the image: 16 characters, its category, and 19 bytes more.
const NAME: usize = 36;
const FIRST: &[u8] = b"626 Kick1       ";

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}

fn row(ram: &[u8], at: usize) -> Option<[u32; 7]> {
    let mut r = [0; 7];
    for (i, r) in r.iter_mut().enumerate() {
        *r = u32_at(ram, at + 4 * i)?;
    }
    let rate = f32::from_bits(r[5]);
    let fits = r[0] <= r[1] && r[1] < r[2] && r[2] < crate::io::nor::SIZE as u32 && r[6] == 1 << 28;
    (fits && (0.01..4.0).contains(&rate)).then_some(r)
}

/// The firmware's list of recordings, once it has put it in RAM.
pub fn catalogue(image: &[u8], ram: &[u8]) -> Vec<Recording> {
    let Some((names, waves)) = tones(image) else { return vec![] };
    let needed = *waves.iter().max().unwrap() as usize + 1;
    let mut at = 0;
    while at + ROW <= ram.len() {
        let count = (0..).take_while(|i| row(ram, at + i * ROW).is_some()).count();
        if count < needed {
            at += 4;
            continue;
        }
        return (0..count)
            .map(|i| {
                let r = row(ram, at + i * ROW).unwrap();
                // A tone's recordings follow its first: the right channel, or higher notes.
                let tone = waves.iter().rposition(|&w| w as usize <= i).unwrap_or(0);
                let text = &image[names + tone * NAME..][..17];
                Recording {
                    start: r[0] as usize,
                    again: r[1] as usize,
                    end: r[2] as usize,
                    loops: r[4] & 1 == 1,
                    rate: f32::from_bits(r[5]) as f64 * crate::dsp::SAMPLE_HZ as f64,
                    name: String::from_utf8_lossy(&text[..16]).trim_end().to_string(),
                    kind: text[16],
                }
            })
            .collect();
    }
    vec![]
}

/// Where the names of the sampled tones are, and the first recording of each.
fn tones(image: &[u8]) -> Option<(usize, Vec<u16>)> {
    let names = image.windows(16).position(|w| w == FIRST)?;
    let named = |i: usize| image.get(names + i * NAME).is_some_and(|c| (0x20..0x7f).contains(c));
    let count = (0..).take_while(|&i| named(i)).count();
    let half = |at: usize| u16::from_le_bytes([image[at], image[at + 1]]);
    // One halfword for the recording and one of flags. Some tones use dozens of recordings.
    let table = (0..image.len().saturating_sub(4 * count)).step_by(2).find(|&at| {
        half(at) == 0 && (1..count).all(|i| (1..=64).contains(&half(at + 4 * i).wrapping_sub(half(at + 4 * i - 4))))
    })?;
    Some((names, (0..count).map(|i| half(table + 4 * i)).collect()))
}

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as i32 as f64 / 2_147_483_648.0
    }
}

/// One turn of a wave from its harmonics' levels, first at index 1.
fn wave(level: impl Fn(usize) -> f64, most: usize) -> Vec<f64> {
    (0..2048).map(|i| (1..=most.clamp(1, 40)).map(|k| level(k) * (TAU * (k * i) as f64 / 2048.0).sin()).sum()).collect()
}

/// Makes a recording's samples, `loud` being the loudest.
pub fn make(r: &Recording) -> Vec<i16> {
    let n = r.end + 1 - r.start;
    let turn = (r.end + 1).saturating_sub(r.again);
    let seed = r.name.bytes().fold(0x9e37_79b9u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    let vary = |i: u32| (seed.rotate_left(i * 7) & 0xff) as f64 / 255.0;
    let mut noise = Noise(seed ^ r.start as u32 | 1);
    let has = |s: &str| r.name.to_lowercase().contains(s);
    let long = n as f64 / r.rate;
    // How much is left at `t` of something that is gone after `s`.
    let gone = |t: f64, s: f64| (-6.0 * t / s).exp();
    // The pitch, near C, that comes round a whole number of times in the loop.
    let near = |hz: f64, of: f64| {
        let turns = (turn as f64 / r.rate * hz / of).round().max(1.0) * of;
        turns * r.rate / turn as f64
    };
    let (mut low, mut last, mut phase) = (0.0, 0.0, 0.0);
    // Noise above and below about 4 kHz.
    let mut split = move || {
        let x = noise.next();
        low += (x - low) * (1.0 - (-TAU * 4000.0 / r.rate).exp());
        (x - low, low)
    };
    let mut out: Vec<f64> = Vec::with_capacity(n);
    if r.kind >= 14 && !has("noise") {
        let root = if r.loops { near(130.8, if r.kind == 19 { 4.0 } else { 1.0 }) } else { 130.8 };
        let most = (r.rate / 2.0 / root) as usize;
        let duty = 0.15 + 0.2 * vary(1);
        let formant = |k: usize, at: f64| gone((k as f64 * root - at).abs(), 900.0);
        let table = match r.kind {
            _ if has("sine") => wave(|k| (k == 1) as u8 as f64, 1),
            _ if has("tri") => wave(|k| if k % 2 == 1 { (2.0 - (k % 4) as f64) / (k * k) as f64 } else { 0.0 }, most),
            _ if has("square") => wave(|k| (k % 2) as f64 / k as f64, most),
            _ if has("pulse") => wave(|k| (TAU / 2.0 * k as f64 * duty).sin() / k as f64, most),
            14 => wave(|k| 0.1 / k as f64 + formant(k, 300.0 + 500.0 * vary(1)) + 0.5 * formant(k, 900.0 + 1500.0 * vary(2)), most),
            16 | 15 => wave(|k| 1.0 / k as f64, most),
            17 => wave(|k| 1.0 / (k as f64).powf(1.6), most.min(12)),
            _ => wave(|k| 1.0 / (k as f64).powf(1.8), most.min(16)),
        };
        // A major chord comes round with its root; a minor one wouldn't.
        let notes: &[f64] = if r.kind == 19 { &[1.0, 1.25, 1.5, 2.0] } else { &[1.0] };
        let hold = if r.loops { (r.again - r.start) as f64 / r.rate } else { f64::MAX };
        let steady = r.kind == 16;
        for i in 0..n {
            let t = i as f64 / r.rate;
            let sum: f64 = notes.iter().map(|m| table[(t * root * m * 2048.0) as usize & 2047]).sum();
            let level = if steady { 1.0 } else { gone(t.min(hold), if r.loops { long * 5.0 } else { long }) };
            out.push(sum * level * (t * 300.0).min(1.0).max(steady as u8 as f64));
        }
    } else {
        let size = if has("low") || has("long") { 0.7 } else if has("high") { 1.45 } else { 1.0 };
        for i in 0..n {
            let t = i as f64 / r.rate;
            let (high, deep) = split();
            // A tone that starts `by` higher and falls within about `s`.
            let mut tone = |hz: f64, by: f64, s: f64| {
                phase += hz * (1.0 + by * gone(t, s)) / r.rate;
                (TAU * phase).sin()
            };
            let metal = |hz: f64| {
                [1.0, 1.342, 1.483, 1.713, 2.07, 2.69].iter().map(|m| (TAU * hz * m * t).sin().signum()).sum::<f64>() / 6.0
            };
            let v = match r.kind {
                1 => tone(44.0 + 16.0 * vary(1), 3.0 + 3.0 * vary(2), 0.12) * gone(t, long) + 0.4 * deep * gone(t, 0.02),
                2 => 0.7 * tone(170.0 + 60.0 * vary(1), 0.5, 0.05) * gone(t, long.min(0.25)) + (0.6 * high + deep) * gone(t, long * (0.7 + 0.3 * vary(2))),
                3 => tone(125.0 * size, 0.5, 0.15) * gone(t, long) + 0.2 * deep * gone(t, 0.03),
                4 => (tone(1650.0 + 300.0 * vary(1), 0.0, 1.0) + (TAU * 480.0 * t).sin() + 0.5 * high) * gone(t, long.min(0.08)),
                5 => {
                    let burst = if t < 0.03 { gone(t % 0.01, 0.02) } else { gone(t - 0.03, long.min(0.4)) };
                    (deep + 0.4 * high) * burst
                }
                6 => (high + 0.5 * (metal(540.0) - last)) * gone(t, long),
                7 => (0.8 * high + 0.5 * (metal(420.0) - last)) * gone(t, long * 1.5) + 0.4 * high * gone(t, 0.05),
                8 => tone(260.0 * size, 0.15, 0.04) * gone(t, long) + 0.3 * deep * gone(t, 0.01),
                9 => tone(1900.0 + 700.0 * vary(1), 0.0, 1.0) * gone(t, long.min(0.12)),
                10 => high * (t / 0.02).min(1.0) * gone((t - 0.02).max(0.0), long),
                11 => ((TAU * 545.0 * size * t).sin().signum() + (TAU * 810.0 * size * t).sin().signum()) * (0.4 * gone(t, 0.06) + 0.4 * gone(t, long)),
                _ if has("noise") => high + deep,
                12 => tone(330.0 * size, 0.4, 0.06) * gone(t, long) + 0.2 * high * gone(t, 0.03),
                _ => tone(200.0 + 500.0 * vary(1), 4.0 * vary(2), long * 0.6) * (TAU * (90.0 + 300.0 * vary(3)) * t).sin() * gone(t, long * 1.3) + 0.2 * deep * gone(t, 0.05),
            };
            last = metal(if r.kind == 6 { 540.0 } else { 420.0 });
            out.push(v);
        }
    }
    if !r.loops {
        // No click at the end.
        let fade = ((r.rate * 0.004) as usize).clamp(1, n);
        for (i, v) in out[n - fade..].iter_mut().enumerate() {
            *v *= 1.0 - i as f64 / fade as f64;
        }
    }
    let peak = out.iter().fold(1e-9, |p: f64, v| p.max(v.abs()));
    out.iter().map(|v| (v / peak * 32000.0) as i16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recording(kind: u8, name: &str, loops: bool) -> Recording {
        Recording { start: 1000, again: if loops { 5500 } else { 1000 }, end: 30_999, loops, rate: 44100.0, name: name.into(), kind }
    }

    #[test]
    fn every_kind_fills_its_place_and_dies_away() {
        for kind in 1..=19 {
            let v = make(&recording(kind, "Thing", false));
            assert_eq!(v.len(), 30_000);
            assert!(v.iter().any(|v| v.abs() > 31_000), "{kind}");
            let peak = |v: &[i16]| v.iter().map(|v| v.unsigned_abs()).max().unwrap();
            assert!(peak(&v[29_980..]) < 4000, "{kind} {}", peak(&v[29_980..]));
        }
    }

    #[test]
    fn a_loop_joins_up() {
        for kind in 14..=19 {
            let v = make(&recording(kind, "OSC Sine", true));
            let first = 4500;
            let step = (v[29_999] as i32 - v[first - 1] as i32).abs();
            assert!(step < 200, "{kind}: {} then {}", v[29_999], v[first]);
        }
    }
}
