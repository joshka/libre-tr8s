//! What happened in a run, so that a fault can be found again. Every control moved is a line that
//! `tr8s boot IMAGE MS --replay LOG` can do over.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Start over beyond this size.
const MOST: u64 = 8 << 20;

pub struct Log(Option<File>);

pub fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("tr8s-test-{}.log", std::process::id())));
    }
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs/TR-8S Emulator.log"))
}

impl Log {
    /// Starts a run. Nothing depends on the log, so it's left out if it can't be written.
    pub fn start(about: &str) -> Log {
        let file = path().and_then(|path| {
            let _ = std::fs::create_dir_all(path.parent()?);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > MOST) {
                let _ = std::fs::remove_file(&path);
            }
            OpenOptions::new().create(true).append(true).open(path).ok()
        });
        let mut log = Log(file);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        log.line(&format!("RUN {now} {about}"));
        log
    }

    pub fn line(&mut self, text: &str) {
        if let Some(file) = &mut self.0 {
            // One write each, so that lines from two runs never mix.
            let _ = file.write_all(format!("{text}\n").as_bytes());
        }
    }

    /// A control moved, `ms` into the run.
    pub fn control(&mut self, ms: u64, what: &str) {
        self.line(&format!("AT {ms}:{what}"));
    }
}

/// Works out when the log needs a line about how live sound is doing.
#[derive(Default)]
pub struct Sound {
    /// Samples the DSPs ran since the last look, and how many there should have been.
    made: usize,
    due: usize,
    /// Gaps up to the last look, and the last line's quality.
    gaps: u64,
    said: Option<usize>,
}

impl Sound {
    /// Looks once in this many samples: a second.
    const EVERY: usize = tr8s_emu::dsp::SAMPLE_HZ as usize;

    /// After each step of sound, with all gaps so far. There is a line for the first second, and then for each
    /// with gaps or a quality that has changed by 5% or to or from full.
    pub fn step(&mut self, made: usize, due: usize, gaps: u64) -> Option<String> {
        self.made += made;
        self.due += due;
        if self.due < Self::EVERY {
            return None;
        }
        // Rounded down, so that 100 is all of them.
        let quality = (100 * self.made / self.due).min(100);
        let new = gaps.saturating_sub(self.gaps);
        let same = self.said.is_some_and(|q| q.abs_diff(quality) < 5 && (q == 100) == (quality == 100));
        (self.made, self.due, self.gaps) = (0, 0, gaps);
        if same && new == 0 {
            return None;
        }
        self.said = Some(quality);
        Some(format!("quality {quality} gaps {new}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_is_logged_when_it_changes() {
        let mut sound = Sound::default();
        // A second in steps of a millisecond.
        let mut second = |made: usize, gaps: u64| {
            let lines: Vec<_> = (0..1000).filter_map(|_| sound.step(made, 96, gaps)).collect();
            assert!(lines.len() < 2);
            lines.concat()
        };
        assert_eq!(second(96, 0), "quality 100 gaps 0");
        assert_eq!(second(96, 0), "");
        assert_eq!(second(95, 0), "quality 98 gaps 0");
        assert_eq!(second(94, 0), "");
        assert_eq!(second(24, 7), "quality 25 gaps 7");
        assert_eq!(second(24, 9), "quality 25 gaps 2");
        assert_eq!(second(96, 9), "quality 100 gaps 0");
    }
}
