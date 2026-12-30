//! WAV files: writes 32-bit float at the DSPs' 96 kHz, reads the common kinds and brings them to that rate.

use crate::dsp::SAMPLE_HZ;

pub fn stereo(samples: impl ExactSizeIterator<Item = [f32; 2]>) -> Vec<u8> {
    float(samples)
}

pub fn float<const CHANNELS: usize>(samples: impl ExactSizeIterator<Item = [f32; CHANNELS]>) -> Vec<u8> {
    let frame = 4 * CHANNELS as u32;
    let bytes = samples.len() as u32 * frame;
    let rate = SAMPLE_HZ as u32;
    let mut out = Vec::with_capacity(bytes as usize + 44);
    out.extend(b"RIFF");
    out.extend((bytes + 36).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    // Format 3 is float.
    out.extend([3, 0, CHANNELS as u8, 0]);
    out.extend(rate.to_le_bytes());
    out.extend((rate * frame).to_le_bytes());
    out.extend([frame as u8, 0, 32, 0]);
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    for v in samples.flatten() {
        out.extend(v.to_le_bytes());
    }
    out
}

/// Reads a WAV file as stereo at 96 kHz, full scale being 1. Mono goes to both sides.
pub fn read(file: &[u8]) -> Result<Vec<[f32; 2]>, String> {
    if file.len() < 12 || &file[..4] != b"RIFF" || &file[8..12] != b"WAVE" {
        return Err("it isn't a WAV file".into());
    }
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let (mut rest, mut format) = (&file[12..], None);
    while rest.len() >= 8 {
        let len = u32::from_le_bytes(rest[4..8].try_into().unwrap()) as usize;
        // A file cut short, or written by something that never came back to fill in the length.
        let body = &rest[8..rest.len().min(8usize.saturating_add(len))];
        match &rest[..4] {
            b"fmt " if body.len() >= 16 => {
                // 0xfffe keeps the real format in the first word of a longer one.
                let kind = match u16_at(body, 0) {
                    0xfffe if body.len() >= 26 => u16_at(body, 24),
                    kind => kind,
                };
                let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                format = Some((kind, u16_at(body, 2) as usize, rate, u16_at(body, 14)));
            }
            b"data" => {
                let (kind, channels, rate, bits) = format.ok_or("its format is missing")?;
                if channels == 0 || !(1000..=768_000).contains(&rate) {
                    return Err(format!("it has {channels} channels at {rate} Hz"));
                }
                let sample: fn(&[u8]) -> f32 = match (kind, bits) {
                    (1, 8) => |b| (b[0] as f32 - 128.0) / 128.0,
                    (1, 16) => |b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0,
                    (1, 24) => |b| i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2_147_483_648.0,
                    (1, 32) => |b| i32::from_le_bytes(b.try_into().unwrap()) as f32 / 2_147_483_648.0,
                    (3, 32) => |b| f32::from_le_bytes(b.try_into().unwrap()),
                    _ => return Err(format!("{bits}-bit sound of kind {kind} isn't supported")),
                };
                let size = bits as usize / 8;
                let sound: Vec<_> = body
                    .chunks_exact(size * channels)
                    .map(|frame| {
                        let left = sample(&frame[..size]);
                        [left, if channels > 1 { sample(&frame[size..2 * size]) } else { left }].map(|v| if v.is_finite() { v } else { 0.0 })
                    })
                    .collect();
                return if sound.is_empty() { Err("it is empty".into()) } else { Ok(at_96k(sound, rate)) };
            }
            _ => {}
        }
        // Chunks start on even bytes.
        rest = rest.get(8usize.saturating_add(len).saturating_add(len & 1)..).unwrap_or(&[]);
    }
    Err("it has no sound in it".into())
}

/// Changes the sample rate with a windowed sinc.
fn at_96k(sound: Vec<[f32; 2]>, rate: u32) -> Vec<[f32; 2]> {
    if rate as u64 == SAMPLE_HZ {
        return sound;
    }
    /// Zero crossings on each side.
    const REACH: f64 = 24.0;
    use std::f64::consts::PI;
    let step = rate as f64 / SAMPLE_HZ as f64;
    // Going down, everything above the new limit has to go.
    let cut = (1.0 / step).min(1.0);
    let half = REACH / cut;
    // Looked up, as songs are long. The error of drawing lines between these is below -90 dB.
    const FINE: f64 = 512.0;
    let weights: Vec<f64> = (0..(half * FINE) as usize + 3)
        .map(|i| {
            let x = i as f64 / FINE;
            let sinc = if i == 0 { 1.0 } else { (PI * x * cut).sin() / (PI * x * cut) };
            if x < half { cut * sinc * (0.5 + 0.5 * (PI * x / half).cos()) } else { 0.0 }
        })
        .collect();
    let weight = |x: f64| {
        let x = x.abs() * FINE;
        let i = x as usize;
        weights[i] + (weights[i + 1] - weights[i]) * (x - i as f64)
    };
    (0..(sound.len() as f64 / step) as usize)
        .map(|i| {
            let at = i as f64 * step;
            let from = (at - half).ceil().max(0.0) as usize;
            let to = ((at + half).floor() as usize).min(sound.len() - 1);
            let mut sum = [0.0f64; 2];
            for (n, s) in sound[from..=to].iter().enumerate() {
                let w = weight((from + n) as f64 - at);
                sum[0] += w * s[0] as f64;
                sum[1] += w * s[1] as f64;
            }
            sum.map(|v| v as f32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(kind: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
        // A chunk of odd length to step over.
        out.extend(b"LIST\x03\0\0\0abc\0fmt \x10\0\0\0");
        out.extend([kind.to_le_bytes(), channels.to_le_bytes()].concat());
        out.extend(rate.to_le_bytes());
        out.extend([0; 6]);
        out.extend(bits.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn what_was_written_reads_back() {
        let sound = [[0.5, -0.25], [1.0, 0.0]];
        assert_eq!(read(&stereo(sound.into_iter())).unwrap(), sound);
    }

    #[test]
    fn whole_numbers_and_mono_are_read() {
        assert_eq!(read(&file(1, 1, 96_000, 16, &[0, 0x40, 0, 0x80])).unwrap(), [[0.5; 2], [-1.0; 2]]);
        assert_eq!(read(&file(1, 2, 96_000, 24, &[0, 0, 0x40, 0, 0, 0xc0])).unwrap(), [[0.5, -0.5]]);
        assert_eq!(read(&file(1, 1, 96_000, 8, &[192])).unwrap(), [[0.5; 2]]);
    }

    #[test]
    fn a_tone_keeps_its_pitch_and_level_at_another_rate() {
        for rate in [44_100u32, 48_000, 192_000] {
            let tone: Vec<u8> = (0..rate / 10).flat_map(|i| ((i as f64 * 1000.0 * std::f64::consts::TAU / rate as f64).sin() as f32).to_le_bytes()).collect();
            let sound = read(&file(3, 1, rate, 32, &tone)).unwrap();
            assert!(sound.len().abs_diff(9600) <= 1);
            for (i, s) in sound.iter().enumerate().take(9000).skip(600) {
                let want = (i as f64 * 1000.0 * std::f64::consts::TAU / 96_000.0).sin() as f32;
                assert!((s[0] - want).abs() < 0.002, "{rate} at {i}: {} for {want}", s[0]);
            }
        }
    }

    #[test]
    fn broken_files_are_refused() {
        assert!(read(b"RIFF").is_err());
        assert!(read(&file(1, 0, 96_000, 16, &[0; 4])).is_err());
        assert!(read(&file(1, 1, 0, 16, &[0; 4])).is_err());
        assert!(read(&file(2, 1, 96_000, 4, &[0; 4])).is_err());
        assert!(read(&file(1, 1, 96_000, 16, &[])).is_err());
        let whole = file(1, 2, 44_100, 16, &[1; 40]);
        (0..whole.len()).for_each(|n| drop(read(&whole[..n])));
    }
}
