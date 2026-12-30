//! An SD card: an image file that is only read, with the blocks written since kept in memory.
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub const BLOCK: usize = 512;
/// Card capacities come in steps of this.
const STEP: u64 = 512 << 10;
/// Up to here a card has standard capacity and addresses in bytes, above it is SDHC.
const STANDARD: u64 = 2 << 30;

type Blocks = BTreeMap<u32, Arc<[u8; BLOCK]>>;

pub struct Card {
    /// Missing for a blank card.
    file: Option<Arc<File>>,
    size: u64,
    /// Blocks written since the image was opened or saved.
    changed: Blocks,
    /// The switch on the card's side.
    pub locked: bool,
    /// Why a block couldn't be read from the image, if that happened.
    pub fault: Option<String>,
}

/// A card that a machine uses while others look at it or save it, and that outlasts a restart.
pub type Shared = Arc<Mutex<Card>>;

impl Card {
    /// A card without a file system.
    pub fn blank(size: u64) -> io::Result<Card> {
        Self::new(None, size)
    }

    /// Reads the image as it's needed, and never writes to it. What doesn't fill a last step of 512 KB
    /// isn't seen, as a card can't have that size.
    pub fn open(path: &Path) -> io::Result<Card> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        Self::new(Some(Arc::new(file)), size)
    }

    /// `blank:MB` for a new card of that many megabytes, or an image's path.
    pub fn named(name: &str) -> io::Result<Card> {
        match name.strip_prefix("blank:") {
            Some(mb) => Self::blank(mb.parse::<u32>().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "blank:MB needs a number of megabytes"))? as u64 * (1 << 20)),
            None => Self::open(name.as_ref()),
        }
    }

    fn new(file: Option<Arc<File>>, size: u64) -> io::Result<Card> {
        let size = size / STEP * STEP;
        // The largest size an SDHC or SDXC card can state.
        if !(1 << 20..=2 << 40).contains(&size) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "an SD card has between 1 MB and 2 TB"));
        }
        Ok(Card { file, size, changed: BTreeMap::new(), locked: false, fault: None })
    }

    pub fn share(self) -> Shared {
        Arc::new(Mutex::new(self))
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn blocks(&self) -> u32 {
        (self.size / BLOCK as u64).min(u32::MAX as u64) as u32
    }

    pub fn high_capacity(&self) -> bool {
        self.size > STANDARD
    }

    /// Blocks that differ from the image, or may.
    pub fn changed(&self) -> usize {
        self.changed.len()
    }

    pub fn read(&mut self, block: u32) -> [u8; BLOCK] {
        if let Some(b) = self.changed.get(&block) {
            return **b;
        }
        let mut b = [0; BLOCK];
        if let Some(Err(e)) = self.file.as_ref().map(|f| f.read_exact_at(&mut b, block as u64 * BLOCK as u64)) {
            self.fault = Some(e.to_string());
        }
        b
    }

    pub fn write(&mut self, block: u32, data: [u8; BLOCK]) {
        self.changed.insert(block, Arc::new(data));
    }
}

/// Writes the card as it is now to a new image, and lets the card go on from that. The machine can go on
/// using the card meanwhile. An existing file is replaced only once the new one is complete, so saving
/// over the image the card came from is safe.
pub fn save(card: &Mutex<Card>, path: &Path) -> io::Result<()> {
    let (file, size, changed) = {
        let c = card.lock().unwrap();
        (c.file.clone(), c.size, c.changed.clone())
    };
    let mut name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_os_string();
    name.push(format!(".{}.part", std::process::id()));
    let part = path.with_file_name(name);
    let mut out = File::create_new(&part)?;
    let written = write(&mut out, file.as_deref(), size, &changed).and_then(|_| {
        let new = File::open(&part)?;
        std::fs::rename(&part, path)?;
        Ok(new)
    });
    match written {
        Ok(new) => {
            let mut c = card.lock().unwrap();
            c.file = Some(Arc::new(new));
            // Keep what was written since.
            c.changed.retain(|n, b| !changed.get(n).is_some_and(|old| Arc::ptr_eq(old, b)));
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

fn write(out: &mut File, from: Option<&File>, size: u64, changed: &Blocks) -> io::Result<()> {
    if let Some(f) = from {
        let mut chunk = vec![0; 1 << 20];
        let mut at = 0;
        while at < size {
            let n = (size - at).min(chunk.len() as u64) as usize;
            f.read_exact_at(&mut chunk[..n], at)?;
            // Zeros become a hole in the file, which mostly empty cards are full of.
            if chunk[..n].iter().any(|&b| b != 0) {
                out.write_all_at(&chunk[..n], at)?;
            }
            at += n as u64;
        }
    }
    out.set_len(size)?;
    for (n, b) in changed {
        out.seek(SeekFrom::Start(*n as u64 * BLOCK as u64))?;
        out.write_all(&b[..])?;
    }
    out.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_changes_only_when_saved_over() {
        let dir = std::env::temp_dir().join(format!("tr8s-card-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("card.img");
        // An odd end, which no card has.
        let image: Vec<u8> = (0..(1 << 20) + 700).map(|i| (i / 512) as u8).collect();
        std::fs::write(&path, &image).unwrap();
        let card = Card::open(&path).unwrap().share();
        assert_eq!(card.lock().unwrap().blocks(), 2048);
        card.lock().unwrap().write(5, [0xaa; BLOCK]);
        assert_eq!(card.lock().unwrap().read(5), [0xaa; BLOCK]);
        assert_eq!(card.lock().unwrap().read(6), [6; BLOCK]);
        assert_eq!(std::fs::read(&path).unwrap(), image);
        save(&card, &path).unwrap();
        let saved = std::fs::read(&path).unwrap();
        assert_eq!(saved.len(), 1 << 20);
        assert!(saved[..5 * BLOCK] == image[..5 * BLOCK] && saved[5 * BLOCK..6 * BLOCK] == [0xaa; BLOCK] && saved[6 * BLOCK..] == image[6 * BLOCK..1 << 20]);
        assert_eq!(card.lock().unwrap().changed(), 0);
        assert_eq!(card.lock().unwrap().read(5), [0xaa; BLOCK]);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(Card::blank(1000).is_err());
    }
}
