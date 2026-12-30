//! What was opened before: the files under File > Open Recent, and the ones to start with next time.
//! Both are text files in the app's folder, so nothing is remembered with `--no-save`.

use crate::{App, FLASH_SIZE, file_name};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MOST: usize = 10;

/// How a file was opened, where the file itself doesn't tell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Firmware, a boot flash dump, saved memory or a sound: `App::open` tells them apart.
    File,
    Samples,
    Card,
}

const KINDS: [(Kind, &str); 3] = [(Kind::File, "file"), (Kind::Samples, "samples"), (Kind::Card, "card")];

#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub kind: Kind,
    pub path: PathBuf,
}

/// The files of a run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Files {
    pub firmware: Option<PathBuf>,
    pub flash: Option<PathBuf>,
    pub samples: Option<PathBuf>,
}

/// Lines of a word, a tab and a path.
fn read(path: &Path) -> Vec<(String, PathBuf)> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('\t')).map(|(word, path)| (word.to_owned(), path.into())).collect()
}

fn write<'a>(path: &Path, lines: impl Iterator<Item = (&'a str, &'a PathBuf)>) -> std::io::Result<()> {
    // The odd path that isn't text or has a line break in it isn't remembered.
    let text: String = lines.filter_map(|(word, p)| p.to_str().filter(|p| !p.contains('\n')).map(|p| format!("{word}\t{p}\n"))).collect();
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text)
}

/// The names to show, with the folder where two are the same.
pub fn titles(recent: &[Recent]) -> Vec<String> {
    let name = |r: &Recent| file_name(&r.path);
    recent
        .iter()
        .map(|r| match r.path.parent() {
            Some(folder) if recent.iter().filter(|o| name(o) == name(r)).count() > 1 => format!("{} — {}", name(r), file_name(folder)),
            _ => name(r),
        })
        .collect()
}

impl App {
    fn recent_file(&self) -> Option<PathBuf> {
        Some(self.folder.as_ref()?.join("recent files"))
    }

    fn last_file(&self) -> Option<PathBuf> {
        Some(self.folder.as_ref()?.join("last opened"))
    }

    pub fn read_recent(&mut self) {
        let Some(file) = self.recent_file() else { return };
        let known = |(word, path): (String, PathBuf)| Some(Recent { kind: KINDS.iter().find(|k| k.1 == word)?.0, path });
        self.recent = Arc::new(read(&file).into_iter().filter_map(known).filter(|r| r.path.exists()).take(MOST).collect());
    }

    fn write_recent(&self) {
        if let Some(file) = self.recent_file() {
            let word = |kind| KINDS.iter().find(|k| k.0 == kind).unwrap().1;
            // Not worth a word if it fails: opening the file worked.
            let _ = write(&file, self.recent.iter().map(|r| (word(r.kind), &r.path)));
        }
    }

    /// Puts a file that was opened at the top of the list.
    pub fn note(&mut self, kind: Kind, path: &Path) {
        if self.folder.is_none() {
            return;
        }
        let path = std::path::absolute(path).unwrap_or_else(|_| path.into());
        let list = Arc::make_mut(&mut self.recent);
        list.retain(|r| r.path != path);
        list.insert(0, Recent { kind, path });
        list.truncate(MOST);
        self.write_recent();
    }

    pub fn open_recent(&mut self, recent: &Recent) {
        if !recent.path.exists() {
            Arc::make_mut(&mut self.recent).retain(|r| r != recent);
            self.write_recent();
            return self.say(format!("{} is no longer there.", recent.path.display()));
        }
        match recent.kind {
            Kind::File => self.take_files(std::slice::from_ref(&recent.path)),
            Kind::Samples if self.choosing() => self.place(&recent.path, Some(crate::files::Slot::Samples)),
            Kind::Samples => self.open_samples(&recent.path),
            Kind::Card => self.insert_card(&recent.path.to_string_lossy()),
        }
    }

    pub fn clear_recent(&mut self) {
        self.recent = Arc::default();
        self.write_recent();
    }

    /// Remembers what is running, to start with it next time.
    pub fn remember_files(&self) {
        let (Some(file), Some(firmware)) = (self.last_file(), &self.files.firmware) else { return };
        let absolute = |p: &PathBuf| std::path::absolute(p).unwrap_or_else(|_| p.clone());
        let lines = [("firmware", Some(firmware)), ("flash", self.files.flash.as_ref()), ("samples", self.files.samples.as_ref())];
        let lines: Vec<_> = lines.into_iter().filter_map(|(word, p)| Some((word, absolute(p?)))).collect();
        let _ = write(&file, lines.iter().map(|(word, p)| (*word, p)));
    }

    /// Closes the firmware because someone asked to, so the next start is empty too.
    pub fn close_firmware(&mut self) {
        self.close();
        self.form = std::mem::take(&mut self.files);
        (self.flash, self.nor) = (None, None);
        if let Some(file) = self.last_file() {
            let _ = std::fs::remove_file(file);
        }
    }

    /// Starts with the files of the last run. If one is gone it says so and starts nothing, as the
    /// firmware would come up with other kits and patterns than last time.
    pub fn open_last(&mut self) {
        let Some(file) = self.last_file() else { return };
        let (mut firmware, mut flash, mut samples) = (None, None, None);
        for (word, path) in read(&file) {
            match word.as_str() {
                "firmware" => firmware = Some(path),
                "flash" => flash = Some(path),
                "samples" => samples = Some(path),
                _ => {}
            }
        }
        // If one can't be opened, the form has the rest.
        self.form = Files { firmware: firmware.clone(), flash: flash.clone(), samples: samples.clone() };
        let Some(firmware) = firmware else { return };
        let load = |path: &Option<PathBuf>| match path {
            Some(p) => std::fs::read(p).map(|b| Some(Arc::new(b))).map_err(|e| format!("Couldn't open {} from last time: {e}", file_name(p))),
            None => Ok(None),
        };
        let (dump, nor) = match (load(&flash), load(&samples)) {
            (Ok(f), Ok(s)) => (f, s),
            (Err(e), _) | (_, Err(e)) => return self.say(e),
        };
        if dump.as_ref().is_some_and(|d| d.len() != FLASH_SIZE) {
            return self.say(format!("{} is no longer a boot flash dump.", file_name(flash.as_ref().unwrap())));
        }
        self.flash = dump;
        self.nor = nor;
        self.originals.extend(flash.iter().chain(&samples).cloned());
        self.files = Files { firmware: None, flash, samples };
        self.open(&[firmware]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("tr8s-app-recent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new();
        app.sound = false;
        app.folder = Some(dir.join("kept"));
        (app, dir)
    }

    fn again(app: App) -> App {
        let folder = app.folder.clone();
        drop(app);
        let mut app = App::new();
        app.sound = false;
        app.folder = folder;
        app.read_recent();
        app
    }

    #[test]
    fn the_newest_ten_files_are_remembered_once_each() {
        let (mut app, dir) = app("ten");
        for n in (0..12).chain([5]) {
            let path = dir.join(format!("{n}.bin"));
            std::fs::write(&path, "x").unwrap();
            app.note(if n == 5 { Kind::Samples } else { Kind::File }, &path);
        }
        let mut app = again(app);
        let names: Vec<_> = titles(&app.recent);
        assert_eq!(names, [5, 11, 10, 9, 8, 7, 6, 4, 3, 2].map(|n| format!("{n}.bin")));
        assert_eq!(app.recent[0].kind, Kind::Samples);

        // One that has gone meanwhile leaves the list, and one that went before isn't in it.
        let gone = app.recent[1].clone();
        std::fs::remove_file(&gone.path).unwrap();
        app.open_recent(&gone);
        assert!(app.message.as_ref().unwrap().0.contains("no longer there"));
        assert_eq!(app.recent.len(), 9);
        std::fs::remove_file(dir.join("10.bin")).unwrap();
        let mut app = again(app);
        assert_eq!(app.recent.len(), 8);
        app.clear_recent();
        assert!(again(app).recent.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_of_the_same_name_show_their_folders() {
        let file = |p: &str| Recent { kind: Kind::File, path: p.into() };
        assert_eq!(titles(&[file("/a/x.bin"), file("/b/x.bin"), file("/b/y.bin")]), ["x.bin — a", "x.bin — b", "y.bin"]);
    }

    #[test]
    fn nothing_is_remembered_without_saving() {
        let mut app = App::new();
        app.note(Kind::File, Path::new("/tmp/x"));
        app.remember_files();
        app.open_last();
        assert!(app.recent.is_empty() && app.run.is_none() && app.message.is_none());
    }

    #[test]
    fn the_last_files_open_again_until_the_firmware_is_closed() {
        let Some(image) = crate::tests::image() else { return };
        let (mut app, dir) = app("last");
        let (flash, samples) = (dir.join("flash.bin"), dir.join("samples.bin"));
        std::fs::write(&flash, vec![0xff; FLASH_SIZE]).unwrap();
        std::fs::write(&samples, vec![0xff; 4096]).unwrap();
        app.open(&[flash.clone(), image.clone()]);
        app.open_samples(&samples);
        assert!(app.run.is_some());
        let files = Files { firmware: Some(image), flash: Some(flash.clone()), samples: Some(samples) };
        assert_eq!(app.files, files);
        app.close();

        let mut app = again(app);
        assert_eq!(app.recent.len(), 3);
        app.open_last();
        assert!(app.run.is_some());
        assert_eq!(app.files, files);
        assert_eq!((app.flash.as_ref().unwrap().len(), app.nor.as_ref().unwrap().len()), (FLASH_SIZE, 4096));

        // Without the dump the firmware would come up with other patterns, so it doesn't.
        app.close();
        std::fs::rename(&flash, dir.join("moved.bin")).unwrap();
        let mut app = again(app);
        app.open_last();
        assert!(app.run.is_none() && app.message.as_ref().unwrap().0.contains("flash.bin"));
        std::fs::rename(dir.join("moved.bin"), &flash).unwrap();

        app.open_last();
        assert!(app.run.is_some());
        app.close_firmware();
        let mut app = again(app);
        app.open_last();
        assert!(app.run.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
