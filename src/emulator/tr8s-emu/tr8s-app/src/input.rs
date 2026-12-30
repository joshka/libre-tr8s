//! What can be plugged into EXT IN: a WAV file, or the Mac's own sound input.
use rune::media::{AudioInputConfig, AudioInputState, AudioInputStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tr8s_emu::dsp::SAMPLE_HZ;

#[derive(Clone)]
pub enum Plug {
    File { path: PathBuf, sound: Arc<Vec<[f32; 2]>> },
    Live(Listening),
}

impl Plug {
    pub fn file(path: &Path) -> Result<Plug, String> {
        let file = std::fs::read(path).map_err(|e| e.to_string())?;
        // The log needs a path that still holds elsewhere.
        let path = std::path::absolute(path).unwrap_or_else(|_| path.into());
        Ok(Plug::File { path, sound: Arc::new(tr8s_emu::wav::read(&file)?) })
    }

    pub fn about(&self) -> String {
        match self {
            Plug::File { path, .. } => path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            Plug::Live(_) => "Mac sound input".into(),
        }
    }

    /// For the log, as `tr8s boot --at` takes it.
    pub fn note(&self) -> String {
        match self {
            Plug::File { path, .. } => format!("ext-in:loop:{}", path.display()),
            Plug::Live(_) => "ext-in:live".into(),
        }
    }
}

/// The Mac's sound input while it is open. It closes with the last copy.
#[derive(Clone)]
pub struct Listening {
    stream: AudioInputStream,
    buffer: Vec<f32>,
}

impl Listening {
    /// Opens the input chosen in System Settings. The first time, macOS asks whether we may.
    pub fn open() -> Result<Listening, String> {
        // Asking for two channels of a microphone that has one could leave the right side empty.
        let devices = rune::media::list_audio_input_devices();
        let channels = devices.iter().find(|d| d.is_default()).map_or(1, |d| d.channels().clamp(1, 2));
        AudioInputStream::open(Self::config(channels)).map(Self::from).map_err(|e| e.to_string())
    }

    fn config(channels: u16) -> AudioInputConfig {
        AudioInputConfig::new(SAMPLE_HZ as u32, channels).buffer_duration(Duration::from_millis(200))
    }

    fn from(stream: AudioInputStream) -> Listening {
        Listening { stream, buffer: vec![0.0; 2 * SAMPLE_HZ as usize / 5] }
    }

    #[cfg(test)]
    pub fn synthetic() -> (Listening, rune::media::AudioInputFeeder) {
        let (stream, feeder) = AudioInputStream::open_synthetic(Self::config(1)).unwrap();
        (Self::from(stream), feeder)
    }

    /// What came in since the last call. One channel goes to both sides, as a plug in L/MONO would.
    pub fn take(&mut self) -> impl Iterator<Item = [f32; 2]> + '_ {
        let n = self.stream.try_read_samples(&mut self.buffer);
        let channels = self.stream.channels() as usize;
        self.buffer[..n].chunks_exact(channels).map(move |f| [f[0], f[channels - 1]])
    }

    /// Why it stopped by itself, if it did.
    pub fn lost(&self) -> Option<String> {
        match self.stream.state() {
            AudioInputState::DeviceLost(why) => Some(why),
            _ => None,
        }
    }
}
