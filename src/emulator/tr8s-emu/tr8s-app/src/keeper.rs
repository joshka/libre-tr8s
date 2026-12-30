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
/// Emulated milliseconds without a write after which the firmware is taken to have finished, unless the
/// screen says otherwise. Storing a kit pauses for 24, and Restore for up to 29.
const SETTLED: u64 = 100;
/// How long a job on the screen may take to start writing when the app quits. A pattern takes 330 and
/// Restore 500. Backup never writes to the flash, so it isn't worth waiting for.
const STARTING: u64 = 1000;
/// The longest to run on when the app quits. Restore takes 7500.
const LONGEST: u64 = 30_000;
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

    /// Saves what the firmware wrote once it's done writing, so that no file ever has half of a job. Call it
    /// often: it never waits for the disk.
    /// Returns a message if saving starts to fail.
    pub fn look(&mut self, m: &mut Machine, ms: u64) -> Option<String> {
        if m.flash_writes() != self.writes {
            self.writes = m.flash_writes();
            self.last = Some(ms);
        }
        if self.last.is_some_and(|last| ms >= last + SETTLED) && !working(m) {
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

    /// Lets the firmware end what it is doing, and saves what is left, before the machine goes. `step` runs
    /// it for a millisecond and returns the time.
    pub fn finish<R>(&mut self, r: &mut R, machine: impl Fn(&mut R) -> &mut Machine, step: impl Fn(&mut R) -> u64) -> Result<(), String> {
        for n in 0..LONGEST {
            let m = machine(r);
            // A button pressed just now takes a moment to show.
            let wait = if working(m) { STARTING } else { SETTLED };
            if m.stopped().is_some() || n >= wait && !self.busy(m) {
                break;
            }
            let now = step(r);
            self.look(machine(r), now);
        }
        // Half a job is worse than none, so what was there before it stays. What came before the job is saved.
        let unfinished = self.busy(machine(r));
        self.join();
        if self.behind {
            self.memory.write(&self.path).map_err(|e| e.to_string())?;
            self.behind = false;
        }
        match machine(r).stopped() {
            _ if !unfinished => Ok(()),
            Some(_) => Err("the firmware stopped while it was writing, so that isn't saved".into()),
            None => Err("the firmware didn't finish writing, so that isn't saved".into()),
        }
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

/// Whether the screen says that a job is under way: "Writing!" for a store, and "Executing" for Restore,
/// Import and the like. Import stops writing for 200 ms between a sound and its entry in the list.
fn working(m: &Machine) -> bool {
    let top = &m.bus.io.lcd.text()[0];
    top.contains("Writing") || top.contains("Executing")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Media, Runner};
    use crate::tests::image;
    use tr8s_emu::card::{Card, Shared};
    use tr8s_emu::front;
    use tr8s_emu::io::nor;
    use tr8s_emu::machine::FLASH_SIZE;

    /// A folder of its own for a test, gone afterwards.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("tr8s-keeper-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Folder(dir)
        }

        fn open(&self) -> Keeper {
            Keeper::open(&self.0, [1; 32], [2; 32]).unwrap().0
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Stands in for the firmware: shows text and writes to the flash at the times in a script.
    struct Script {
        m: Machine,
        ms: u64,
        /// When, what the screen shows from then on, and a sector to write to.
        script: Vec<(u64, &'static str, Option<u32>)>,
    }

    impl Script {
        fn new(script: &[(u64, &'static str, Option<u32>)]) -> Script {
            Script { m: Machine::new(&[0; 0x1000], vec![0xff; FLASH_SIZE]), ms: 0, script: script.into() }
        }

        fn step(&mut self) -> u64 {
            self.ms += 1;
            for (_, text, sector) in self.script.iter().filter(|s| s.0 == self.ms) {
                self.m.bus.io.lcd.ddram[..16].copy_from_slice(format!("{text:<16}").as_bytes());
                if let Some(n) = sector {
                    self.m.bus.io.nor.restore(*n as usize * nor::SECTOR, &[7; nor::SECTOR]);
                    self.m.bus.io.nor.unsaved.insert(*n);
                    self.m.bus.io.nor.writes += 1;
                }
            }
            self.ms
        }

        fn run(&mut self, keeper: &mut Keeper, until: u64) {
            while self.ms < until {
                let ms = self.step();
                assert_eq!(keeper.look(&mut self.m, ms), None);
            }
        }

        fn finish(&mut self, keeper: &mut Keeper) -> Result<(), String> {
            keeper.finish(self, |s| &mut s.m, Script::step)
        }
    }

    fn sectors(keeper: &Keeper) -> usize {
        keeper.memory().size() / nor::SECTOR
    }

    #[test]
    fn a_job_is_kept_as_a_whole_however_long_it_pauses() {
        let folder = Folder::new("pauses");
        let mut k = folder.open();
        let mut s = Script::new(&[(1, "Executing", None), (10, "Executing", Some(0)), (900, "Executing", Some(1)), (910, "Completed!", None)]);
        s.run(&mut k, 905);
        assert_eq!(sectors(&k), 0);
        s.run(&mut k, 1100);
        assert_eq!(sectors(&k), 2);
        // Without a job on the screen, soon after the last write.
        s.script = vec![(1200, "", Some(2))];
        s.run(&mut k, 1299);
        assert_eq!(sectors(&k), 2);
        s.run(&mut k, 1300);
        assert_eq!(sectors(&k), 3);
        s.finish(&mut k).unwrap();
        drop(k);
        assert_eq!(sectors(&folder.open()), 3);
    }

    #[test]
    fn quitting_waits_for_a_job_to_start_and_to_end() {
        let folder = Folder::new("waits");
        let mut k = folder.open();
        let mut s = Script::new(&[(20, "Writing!", None), (500, "Writing!", Some(0)), (9000, "Writing!", Some(1)), (9010, "Completed!", None)]);
        s.finish(&mut k).unwrap();
        drop(k);
        assert_eq!(sectors(&folder.open()), 2);
        // Backup shows the same, but there's nothing to wait for.
        let mut s = Script::new(&[(1, "Executing", None)]);
        s.finish(&mut folder.open()).unwrap();
        assert_eq!(s.ms, STARTING);
    }

    #[test]
    fn half_a_job_is_not_saved_but_what_came_before_is() {
        let folder = Folder::new("half");
        let mut k = folder.open();
        let mut s = Script::new(&[(1, "", Some(0)), (200, "Executing", Some(1))]);
        s.run(&mut k, 150);
        assert_eq!(sectors(&k), 1);
        let why = s.finish(&mut k).unwrap_err();
        assert!(why.contains("didn't finish"), "{why}");
        drop(k);
        assert_eq!(sectors(&folder.open()), 1);

        // The same when the firmware crashes, even if the disk was behind.
        let folder = Folder::new("crash");
        let mut k = folder.open();
        let mut s = Script::new(&[(1, "", Some(0)), (200, "Executing", Some(1))]);
        s.run(&mut k, 201);
        k.join();
        std::fs::remove_file(&k.path).unwrap();
        k.behind = true;
        s.m.cpu[0].stop = Some(tr8s_emu::cpu::Stop::Breakpoint { pc: 0, imm: 0 });
        assert!(s.finish(&mut k).unwrap_err().contains("stopped"));
        drop(k);
        assert_eq!(sectors(&folder.open()), 1);
    }

    fn run(r: &mut Runner, ms: u64) {
        r.run_until(r.ms() + ms);
        assert_eq!(r.m.stopped(), None);
    }

    fn tap(r: &mut Runner, id: u8) {
        r.m.button(id, true);
        run(r, 50);
        r.m.button(id, false);
        run(r, 600);
    }

    fn screen(r: &Runner) -> String {
        r.m.bus.io.lcd.text().join("|")
    }

    fn start(media: &Media, card: &Shared) -> Runner {
        let mut r = Runner::new(media);
        r.m.insert_card(Some(card.clone()));
        run(&mut r, 3500);
        r
    }

    /// Goes to an item under UTILITY and says OK to it.
    fn utility(r: &mut Runner, item: &str) {
        tap(r, front::UTILITY);
        for _ in 0..100 {
            if screen(r).contains(item) {
                break;
            }
            r.m.encoder(0, 1);
            run(r, 100);
        }
        run(r, 1500);
        for _ in 0..4 {
            tap(r, front::ENTER);
            if screen(r).contains("[OK]") {
                break;
            }
        }
        // Cancel is chosen, and blinks.
        assert!(screen(r).contains("[OK]"), "{}", screen(r));
        r.m.encoder(0, 1);
        run(r, 100);
        r.m.button(front::ENTER, true);
        run(r, 50);
        r.m.button(front::ENTER, false);
    }

    fn completed(r: &mut Runner) {
        for _ in 0..2000 {
            if screen(r).contains("Completed") {
                return;
            }
            run(r, 50);
        }
        panic!("not done: {}", screen(r));
    }

    #[test]
    #[ignore = "takes minutes: cargo test --release restore -- --ignored"]
    fn quitting_during_a_restore_ends_it_first() {
        let Some(image) = image() else { return };
        let media = |memory| Media { image: std::fs::read(&image).unwrap().into(), flash: None, nor: None, memory, stand_ins: false, known: true, usbdiag: false };
        let card = Card::blank(128 << 20).unwrap().share();
        let mut r = start(&media(None), &card);
        utility(&mut r, "Format ");
        completed(&mut r);
        let mut r = start(&media(None), &card);
        utility(&mut r, "Backup ");
        completed(&mut r);

        // Once to the end, and once quit in the middle of it.
        let folder = Folder::new("restore");
        let quit_after = |ms: Option<u64>| {
            let mut k = folder.open();
            k.forget().unwrap();
            let mut r = start(&media(None), &card);
            utility(&mut r, "Restore ");
            match ms {
                Some(ms) => for _ in 0..ms {
                    r.step();
                    let now = r.ms();
                    k.look(&mut r.m, now);
                    // Killed here, nothing would be half done.
                    assert!(k.memory().is_empty());
                },
                None => completed(&mut r),
            }
            let start = Instant::now();
            k.finish(&mut r, |r| &mut r.m, |r| { r.step(); r.ms() }).unwrap();
            println!("quit after {ms:?}: {:?}, {} bytes, {}", start.elapsed(), k.memory().size(), screen(&r));
            drop(k);
            folder.open().memory().clone()
        };
        let whole = quit_after(None);
        assert!(whole.size() > 50_000_000);
        for ms in [100, 3000] {
            assert!(quit_after(Some(ms)) == whole, "after {ms} ms");
        }
    }
}
