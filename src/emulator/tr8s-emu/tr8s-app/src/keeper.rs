//! Keeps what the firmware writes to its flash in a file of our own, so that it's there the next time.
//!
//! There is one file for each firmware image and boot flash dump. Neither of those is ever written to.
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tr8s_emu::machine::Machine;
use tr8s_emu::memory::{Memory, Sum, sum_of};

pub const EXTENSION: &str = "tr8smem";
/// Emulated milliseconds without a write after which the firmware is taken to have finished. Storing a
/// pattern writes for about 300.
const SETTLED: u64 = 500;
/// The longest to run on for that when the app quits.
const LONGEST: u64 = 5000;
const RETRY: Duration = Duration::from_secs(5);

/// Where the app keeps its files.
pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/TR-8S Emulator"))
}

pub struct Keeper {
    path: PathBuf,
    memory: Memory,
    /// Held as long as this machine runs, so that a second app can't undo what the first one saves.
    _lock: File,
    /// Writes to the flash so far, and when the last one came if it isn't collected yet.
    writes: u64,
    last: Option<u64>,
    /// Whether `memory` has something that no file has, or that is being written.
    behind: bool,
    job: Option<JoinHandle<std::io::Result<()>>>,
    failed: Option<(Instant, String)>,
}

impl Keeper {
    /// What was kept for this firmware and dump, or nothing yet. Also returns something to tell the user,
    /// if there is. An error says why nothing can be kept.
    pub fn open(folder: &Path, image: Sum, dump: Sum) -> Result<(Keeper, Option<String>), String> {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        let path = folder.join(name(image, dump));
        let lock = File::create(path.with_extension("lock")).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => "another window of this app has this memory open".to_string(),
            TryLockError::Error(e) => e.to_string(),
        })?;
        let mut news = None;
        let read = std::fs::read(&path).and_then(|b| Memory::read(&b));
        let memory = match read {
            Ok(memory) if (memory.image, memory.dump) == (image, dump) => memory,
            Err(e) if e.kind() == ErrorKind::NotFound => Memory::new(image, dump),
            Err(e) if e.kind() != ErrorKind::InvalidData => return Err(e.to_string()),
            _ => {
                // Kept, as something may still be got out of it.
                let aside = set_aside(&path, "damaged").map_err(|e| e.to_string())?;
                news = Some(format!("Your saved kits and patterns can't be read, so this is the original memory. The file is now {}.", aside.display()));
                Memory::new(image, dump)
            }
        };
        Ok((Keeper { path, memory, _lock: lock, writes: 0, last: None, behind: false, job: None, failed: None }, news))
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Goes on from this instead of what was kept, which is set aside.
    pub fn adopt(&mut self, memory: Memory) -> std::io::Result<Option<PathBuf>> {
        let aside = self.forget()?;
        let image = self.memory.image;
        self.memory = memory;
        self.memory.image = image;
        // If this fails, it is tried again along with the next changes.
        self.behind = true;
        self.memory.write(&self.path)?;
        self.behind = false;
        Ok(aside)
    }

    /// Goes back to the original memory. What was kept moves to a file of its own, if there was anything.
    pub fn forget(&mut self) -> std::io::Result<Option<PathBuf>> {
        let aside = match set_aside(&self.path, "set aside") {
            Ok(to) => Some(to),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        self.memory = Memory::new(self.memory.image, self.memory.dump);
        Ok(aside)
    }

    /// Saves what the firmware wrote once it's done writing. Call it often: it never waits for the disk.
    /// Returns a message if saving starts to fail.
    pub fn look(&mut self, m: &mut Machine, ms: u64) -> Option<String> {
        if m.flash_writes() != self.writes {
            self.writes = m.flash_writes();
            self.last = Some(ms);
        }
        if self.last.is_some_and(|last| ms >= last + SETTLED) {
            self.last = None;
            self.behind |= self.memory.collect(m);
        }
        let mut news = None;
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            news = self.join();
        }
        let waiting = self.failed.as_ref().is_some_and(|f| f.0.elapsed() < RETRY);
        if self.behind && self.job.is_none() && !waiting {
            self.behind = false;
            let (memory, path) = (self.memory.clone(), self.path.clone());
            self.job = Some(std::thread::spawn(move || memory.write(&path)));
        }
        news
    }

    /// Waits for a save. Returns why it failed, unless the one before did too.
    fn join(&mut self) -> Option<String> {
        let done = self.job.take()?.join().unwrap_or_else(|_| Err(std::io::Error::other("the save broke off")));
        let Err(e) = done else {
            self.failed = None;
            return None;
        };
        self.behind = true;
        let first = self.failed.is_none();
        self.failed = Some((Instant::now(), e.to_string()));
        first.then(|| format!("Couldn't save your kits and patterns: {e}. Trying again."))
    }

    /// Whether the firmware may be in the middle of writing.
    fn busy(&self, m: &Machine) -> bool {
        self.last.is_some() || m.flash_writes() != self.writes
    }

    /// Saves what is left before the machine goes. `step` runs it for a millisecond and returns the time.
    pub fn finish<R>(&mut self, r: &mut R, machine: impl Fn(&mut R) -> &mut Machine, step: impl Fn(&mut R) -> u64) -> Result<(), String> {
        for n in 0..LONGEST {
            if n > 0 && !self.busy(machine(r)) || machine(r).stopped().is_some() {
                break;
            }
            let now = step(r);
            self.look(machine(r), now);
        }
        if machine(r).stopped().is_some() && self.busy(machine(r)) {
            return Err("the firmware stopped while it was writing, so that isn't saved".into());
        }
        // Still writing after all this time: as if it had been switched off.
        self.behind |= self.memory.collect(machine(r));
        self.join();
        if !self.behind {
            return Ok(());
        }
        self.behind = false;
        self.memory.write(&self.path).map_err(|e| e.to_string())
    }

    /// How things stand, for the inspector.
    pub fn about(&self) -> String {
        match &self.failed {
            Some((_, why)) => format!("Not saved: {why}"),
            None if self.behind || self.job.is_some() || self.last.is_some() => "Saving".into(),
            None if self.memory.is_empty() => "None yet".into(),
            None => format!("{} saved", crate::engine::bytes(self.memory.size() as u64)),
        }
    }
}

fn name(image: Sum, dump: Sum) -> String {
    let short = |s: Sum| s[..6].iter().map(|b| format!("{b:02x}")).collect::<String>();
    let dump = if dump == sum_of(None) { "empty".into() } else { short(dump) };
    format!("firmware {} dump {dump}.{EXTENSION}", short(image))
}

/// Renames a file to one that doesn't exist yet.
fn set_aside(path: &Path, why: &str) -> std::io::Result<PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let to = (1..).map(|n| path.with_file_name(format!("{stem} {why} {n}.{EXTENSION}"))).find(|p| !p.exists()).unwrap();
    std::fs::rename(path, &to)?;
    Ok(to)
}
