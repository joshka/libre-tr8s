//! Playing back what the firmware's DSP programs made.
use crate::engine::Take;
use rune::media::{AudioOutput, AudioOutputSpec, SampleFormat};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tr8s_emu::dsp::SAMPLE_HZ;

/// Playback brings the loudest moment up to this. The file keeps the DSPs' own levels, which are
/// low: how much the device's analog side adds isn't known.
const PEAK: f32 = 0.5;

pub struct Player {
    _output: AudioOutput,
    at: Arc<AtomicUsize>,
    len: usize,
}

impl Player {
    pub fn start(take: Take) -> Result<Player, String> {
        Self::with(take, AudioOutput::open)
    }

    fn with<E: ToString>(take: Take, open: impl FnOnce(AudioOutputSpec) -> Result<AudioOutput, E>) -> Result<Player, String> {
        let peak = take.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
        let gain = if peak > 0.0 { PEAK / peak } else { 1.0 };
        let (at, len) = (Arc::new(AtomicUsize::new(0)), take.len());
        let next = at.clone();
        let spec = AudioOutputSpec::new(SampleFormat::F32, SAMPLE_HZ as u32, 2).app_name("TR-8S").on_render(move |out, _| {
            let from = next.fetch_add(out.len() / 2, Ordering::Relaxed);
            for (n, frame) in out.chunks_exact_mut(2).enumerate() {
                let s = take.get(from + n).copied().unwrap_or_default();
                frame.copy_from_slice(&s.map(|v| v * gain));
            }
            out.len() / 2
        });
        let output = open(spec).map_err(|e| e.to_string())?;
        output.play();
        Ok(Player { _output: output, at, len })
    }

    pub fn done(&self) -> bool {
        // A little past the end, so the output's own buffer empties too.
        self.at.load(Ordering::Relaxed) > self.len + SAMPLE_HZ as usize / 5
    }
}

pub fn save(take: &Take, path: &Path) -> std::io::Result<()> {
    std::fs::write(path, tr8s_emu::wav::stereo(take.iter().copied()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn plays_to_the_end_and_saves_what_was_recorded() {
        let take: Take = Arc::new((0..4800).map(|n| [(n as f32 * 0.02).sin() * 0.01, 0.0]).collect());
        let player = Player::with(take.clone(), AudioOutput::open_silent).unwrap();
        let start = Instant::now();
        while !player.done() {
            assert!(start.elapsed() < Duration::from_secs(5), "still playing");
            std::thread::sleep(Duration::from_millis(10));
        }
        let path = std::env::temp_dir().join(format!("tr8s-take-{}.wav", std::process::id()));
        save(&take, &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(bytes.len(), 44 + 4800 * 8);
        assert_eq!(bytes[44 + 80..44 + 84], take[10][0].to_le_bytes());
    }
}
