//! What the firmware has written to its two flash chips, kept apart from the dumps a run starts from.
//!
//! A file holds only the blocks that were written, and the checksum of the boot flash dump they belong to:
//! on another dump they would mix two sets of kits and patterns. The dumps themselves are never changed.
use crate::io::{flash, nor};
use crate::machine::{FLASH_SIZE, Machine};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

/// Starts every file, with the number of the format.
const MAGIC: &[u8] = b"TR8S-MEMORY 1\n";

pub type Sum = [u8; 32];

pub fn sum(bytes: &[u8]) -> Sum {
    Sha256::digest(bytes).into()
}

/// Stands for the memory of `empty`. Raise the number if what that makes changes, and keep making the old
/// one for the files that have the old number.
const EMPTY: Sum = *b"empty memory 1                  ";

/// The checksum of a boot flash dump, or a name of its own for the empty memory.
pub fn sum_of(dump: Option<&[u8]>) -> Sum {
    dump.map_or(EMPTY, sum)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Chip {
    /// Kits, patterns and settings.
    Boot,
    /// Imported samples.
    Samples,
}

impl Chip {
    fn block(self) -> usize {
        match self {
            Chip::Boot => flash::BLOCK,
            Chip::Samples => nor::SECTOR,
        }
    }

    fn size(self) -> usize {
        match self {
            Chip::Boot => FLASH_SIZE,
            Chip::Samples => nor::SIZE,
        }
    }
}

/// Cheap to clone, so that it can be written to a file while the machine goes on.
#[derive(Clone, Debug, PartialEq)]
pub struct Memory {
    /// The firmware that wrote it.
    pub image: Sum,
    /// The boot flash dump it changes.
    pub dump: Sum,
    blocks: BTreeMap<(Chip, u32), Arc<[u8]>>,
}

impl Memory {
    pub fn new(image: Sum, dump: Sum) -> Memory {
        Memory { image, dump, blocks: BTreeMap::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// How many bytes it replaces.
    pub fn size(&self) -> usize {
        self.blocks.values().map(|b| b.len()).sum()
    }

    /// Takes over what was written since the last time, and tells whether there was anything.
    pub fn collect(&mut self, m: &mut Machine) -> bool {
        let io = &mut m.bus.io;
        let boot = std::mem::take(&mut io.qspi.flash.unsaved).into_iter().map(|n| (Chip::Boot, n));
        let samples = std::mem::take(&mut io.nor.unsaved).into_iter().map(|n| (Chip::Samples, n));
        let mut any = false;
        for (chip, n) in boot.chain(samples) {
            let data = if chip == Chip::Boot { &io.qspi.flash.data } else { &io.nor.data };
            let from = (n as usize * chip.block()).min(data.len());
            let mut block = data[from..(from + chip.block()).min(data.len())].to_vec();
            block.resize(chip.block(), 0xff);
            self.blocks.insert((chip, n), block.into());
            any = true;
        }
        any
    }

    /// The boot flash with the changes made to it. For `flash_for`, which then puts the firmware in.
    pub fn boot_flash(&self, dump: Option<Vec<u8>>) -> Vec<u8> {
        let mut data = match dump {
            Some(dump) => dump,
            None => crate::empty::flash(),
        };
        data.resize(FLASH_SIZE, 0xff);
        for ((_, n), block) in self.blocks.iter().filter(|b| b.0.0 == Chip::Boot) {
            let at = *n as usize * flash::BLOCK;
            data[at..at + flash::BLOCK].copy_from_slice(block);
        }
        data
    }

    /// Puts the imported samples into the sample flash, after its dump.
    pub fn put_samples(&self, nor: &mut nor::Nor) {
        for ((_, n), block) in self.blocks.iter().filter(|b| b.0.0 == Chip::Samples) {
            nor.restore(*n as usize * nor::SECTOR, block);
        }
    }

    /// Whether a file starts like one of these.
    pub fn is_one(bytes: &[u8]) -> bool {
        bytes.starts_with(MAGIC)
    }

    /// `InvalidData` means that the file isn't one of these, or not as it was written.
    pub fn read(bytes: &[u8]) -> io::Result<Memory> {
        Self::parse(bytes).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "it is damaged, or isn't saved TR-8S memory"))
    }

    fn parse(bytes: &[u8]) -> Option<Memory> {
        let (body, end) = bytes.split_last_chunk::<32>()?;
        if !Self::is_one(body) || sum(body) != *end {
            return None;
        }
        let mut rest = &body[MAGIC.len()..];
        let image = *rest.split_off(..32)?.first_chunk()?;
        let dump = *rest.split_off(..32)?.first_chunk()?;
        let mut memory = Memory::new(image, dump);
        while !rest.is_empty() {
            let chip = match rest.split_off_first()? {
                0 => Chip::Boot,
                1 => Chip::Samples,
                _ => return None,
            };
            let n = u32::from_le_bytes(*rest.split_off(..4)?.first_chunk()?);
            if n as usize >= chip.size() / chip.block() {
                return None;
            }
            memory.blocks.insert((chip, n), rest.split_off(..chip.block())?.into());
        }
        Some(memory)
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        let mut bytes = [MAGIC, &self.image, &self.dump].concat();
        for ((chip, n), block) in &self.blocks {
            bytes.push(*chip as u8);
            bytes.extend(n.to_le_bytes());
            bytes.extend_from_slice(block);
        }
        bytes.extend(sum(&bytes));
        replace(path, &bytes)
    }
}

/// Writes a file so that, whatever happens meanwhile, there is either the old one or all of the new one.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_os_string();
    name.push(format!(".{}.part", std::process::id()));
    let part = path.with_file_name(name);
    let written = std::fs::File::create(&part).and_then(|mut f| {
        f.write_all(bytes)?;
        // On the disk before it takes the old one's place.
        f.sync_all()?;
        std::fs::rename(&part, path)
    });
    // The new name too, or a power cut could still bring back the old file. The file is whole either way, so
    // a system that can't do this is no failure.
    if written.is_ok() && let Some(dir) = path.parent() {
        let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Memory {
        let mut m = Memory::new([1; 32], [2; 32]);
        m.blocks.insert((Chip::Boot, 0xa0), vec![7; flash::BLOCK].into());
        m.blocks.insert((Chip::Samples, 0x68), vec![9; nor::SECTOR].into());
        m
    }

    #[test]
    fn a_file_brings_back_the_same_and_leaves_nothing_else_behind() {
        let dir = std::env::temp_dir().join(format!("tr8s-memory-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.tr8smem");
        std::fs::write(&path, "old").unwrap();
        sample().write(&path).unwrap();
        assert_eq!(Memory::read(&std::fs::read(&path).unwrap()).unwrap(), sample());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // A folder can't be replaced, and the attempt is cleared away.
        std::fs::create_dir(dir.join("b")).unwrap();
        assert!(sample().write(&dir.join("b")).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        // Damage anywhere shows.
        let good = std::fs::read(&path).unwrap();
        for at in [0, 20, 60, 90, good.len() / 2, good.len() - 1] {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert_eq!(Memory::read(&bad).unwrap_err().kind(), io::ErrorKind::InvalidData, "at {at}");
        }
        for len in [0, 14, 78, 110, good.len() - 1] {
            assert!(Memory::read(&good[..len]).is_err(), "{len} bytes");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changes_go_on_top_of_what_they_were_made_to() {
        let mut m = sample();
        m.dump = sum_of(None);
        assert_eq!(&m.boot_flash(None)[0xd0_001c..0xd0_0020], b"KIT ");
    }

    #[test]
    fn only_the_blocks_written_replace_the_dump() {
        let flash = sample().boot_flash(Some(vec![3; FLASH_SIZE]));
        assert!(flash[..0xa0_0000].iter().all(|&b| b == 3) && flash[0xa0_0000..0xa1_0000].iter().all(|&b| b == 7) && flash[0xa1_0000..].iter().all(|&b| b == 3));
        let mut nor = nor::Nor::default();
        nor.data = vec![3; 0x40_0000];
        sample().put_samples(&mut nor);
        assert_eq!((nor.data.len(), nor.data[0xd0_0000], nor.data[0x50_0000]), (0xd2_0000, 9, 0xff));
        // Between them nothing is known.
        assert_eq!(nor.gap, 0x40_0000..0xd0_0000);
    }
}
