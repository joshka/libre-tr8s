//! The sample store: a 64 MB parallel NOR flash behind an address/data/status port at
//! 0x411000E0, 0x411000E4 and 0x411000E8. It is seen at 0x10000000 in
//! the port's address space and takes AMD-style commands.

pub const BASE: u32 = 0x1000_0000;
pub const SIZE: usize = 64 << 20;
pub const SECTOR: usize = 0x2_0000;
/// The same addresses in the processors' own memory. usbdiag has core 1 read the chip there.
pub const WINDOW: std::ops::Range<u32> = BASE..BASE + SIZE as u32;

#[derive(Default)]
pub struct Nor {
    /// What is known of the chip; the rest reads as erased.
    pub data: Vec<u8>,
    /// The part of `data` that isn't known either: from the end of the dump to where the firmware wrote.
    pub gap: std::ops::Range<usize>,
    addr: u32,
    out: u16,
    /// Command cycles so far.
    cycles: Vec<u8>,
    /// Words still to come of a buffered write.
    buffered: Option<usize>,
    cfi: bool,
    /// Sector protection commands (0xC0) are being accepted.
    protection: bool,
    protected: std::collections::BTreeSet<usize>,
    pub reads: u64,
    pub unknown_reads: u64,
    pub programmed: u64,
    /// Sectors changed since they were last collected to be saved.
    pub unsaved: std::collections::BTreeSet<u32>,
    /// Words programmed and sectors erased.
    pub writes: u64,
}

impl Nor {
    fn word(&self, at: usize) -> u16 {
        match self.data.get(at..at + 2) {
            Some(b) => u16::from_le_bytes([b[0], b[1]]),
            None => 0xffff,
        }
    }

    fn put(&mut self, at: usize, v: u16) {
        self.reach(at, at + 2);
        self.data[at..at + 2].copy_from_slice(&v.to_le_bytes());
        self.changed(at);
    }

    /// Makes room to write from `at` to `end`.
    fn reach(&mut self, at: usize, end: usize) {
        if self.gap.contains(&at) {
            self.gap.end = at;
        }
        if at > self.data.len() && self.gap.is_empty() {
            self.gap = self.data.len()..at;
        }
        if self.data.len() < end {
            self.data.resize(end, 0xff);
        }
    }

    fn changed(&mut self, at: usize) {
        self.unsaved.insert((at / SECTOR) as u32);
        self.writes += 1;
    }

    /// Puts back what was saved.
    pub fn restore(&mut self, at: usize, block: &[u8]) {
        self.reach(at, at + block.len());
        self.data[at..at + block.len()].copy_from_slice(block);
    }

    pub fn read(&self, off: u32) -> u32 {
        match off {
            0xe0 => self.addr,
            0xe4 => 0,
            _ => self.out as u32,
        }
    }

    /// A direct read of `size` bytes in `WINDOW`.
    pub fn read_window(&self, a: u32, size: u32) -> u32 {
        (0..size).fold(0, |v, n| {
            let at = a.wrapping_add(n);
            let byte = self.read_at(at) >> (8 * (at & 1)) & 0xff;
            v | (byte as u32) << (8 * n)
        })
    }

    /// Data latched by a read strobe. A debugger's read has a private address
    /// and latch, and never issues commands to the sample store.
    pub(crate) fn read_at(&self, addr: u32) -> u16 {
        let at = (addr & !1).wrapping_sub(BASE) as usize;
        if self.protection {
            !self.protected.contains(&(at / SECTOR)) as u16
        } else if self.cfi {
            cfi(at / 2 & 0xff)
        } else if at < SIZE {
            self.word(at)
        } else {
            0xffff
        }
    }

    pub fn write(&mut self, off: u32, v: u32) {
        let at = (self.addr & !1).wrapping_sub(BASE) as usize;
        match off {
            0xe0 => self.addr = v,
            0xe8 => {
                self.reads += 1;
                let known = at + 1 < self.data.len();
                self.unknown_reads += !known as u64;
                self.out = self.read_at(self.addr);
            }
            _ if at < SIZE => self.command(at, v as u16),
            _ => {}
        }
    }

    fn command(&mut self, at: usize, v: u16) {
        let low = v as u8;
        if self.protection {
            // Sector protection bits: 0xA0 then 0 protects a sector, 0x80 0x30 clears them all.
            match (self.cycles.as_slice(), low) {
                ([0xa0], _) => {
                    self.protected.insert(at / SECTOR);
                    self.cycles.clear();
                }
                ([0x80], 0x30) => {
                    self.protected.clear();
                    self.cycles.clear();
                }
                ([0x90], _) => {
                    self.protection = false;
                    self.cycles.clear();
                }
                _ => self.cycles = vec![low],
            }
            return;
        }
        // Buffered programming: 0x25, the count less one, that many words, then 0x29.
        if let Some(left) = self.buffered {
            self.buffered = left.checked_sub(1);
            if left > 0 {
                self.put(at, self.word(at) & v);
                self.programmed += 1;
            }
            return;
        }
        match (self.cycles.as_slice(), low) {
            ([0xaa, 0x55, 0xa0], _) => {
                self.put(at, self.word(at) & v);
                self.programmed += 1;
                self.cycles.clear();
            }
            ([0xaa, 0x55, 0x80, 0xaa, 0x55], 0x30) => {
                let s = at & !(SECTOR - 1);
                if self.data.len() > s {
                    let end = (s + SECTOR).min(self.data.len());
                    self.data[s..end].fill(0xff);
                    self.changed(s);
                }
                self.cycles.clear();
            }
            ([0xaa, 0x55, 0x25], _) => {
                self.buffered = Some(low as usize + 1);
                self.cycles.clear();
            }
            ([0xaa, 0x55], 0xc0) => {
                self.protection = true;
                self.cycles.clear();
            }
            (_, 0xf0) => {
                self.cycles.clear();
                self.cfi = false;
            }
            ([], 0x98) => self.cfi = true,
            ([], 0xaa) | ([0xaa], 0x55) | ([0xaa, 0x55], 0xa0 | 0x80 | 0x25) => self.cycles.push(low),
            ([0xaa, 0x55, 0x80], 0xaa) | ([0xaa, 0x55, 0x80, 0xaa], 0x55) => self.cycles.push(low),
            _ => self.cycles.clear(),
        }
    }
}

/// Query answers: "QRY", 64 MB, one region of 512 sectors of 128 KB.
fn cfi(i: usize) -> u16 {
    match i {
        0x10 => b'Q' as u16,
        0x11 => b'R' as u16,
        0x12 => b'Y' as u16,
        0x13 => 2,
        0x27 => 26,
        0x2a => 5,
        0x2c => 1,
        0x2d => 0xff,
        0x2e => 1,
        0x30 => 2,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_reads_any_size_at_any_address() {
        let nor = Nor { data: vec![0x11, 0x22, 0x33, 0x44, 0x55], ..Default::default() };
        assert_eq!(nor.read_window(BASE, 4), 0x4433_2211);
        assert_eq!(nor.read_window(BASE + 1, 2), 0x3322);
        assert_eq!(nor.read_window(BASE + 3, 1), 0x44);
        // Beyond what is known it reads as erased, to the end of the chip.
        assert_eq!(nor.read_window(BASE + SIZE as u32 - 4, 4), u32::MAX);
    }

    #[test]
    fn a_whole_buffer_of_256_words_is_programmed() {
        let mut nor = Nor::default();
        let mut put = |at: u32, v: u32| {
            nor.write(0xe0, BASE + 2 * at);
            nor.write(0xe4, v);
        };
        for (at, v) in [(0x555, 0xaa), (0x2aa, 0x55), (0x1000, 0x25), (0x1000, 0xff)] {
            put(at, v);
        }
        (0..256).for_each(|n| put(0x1000 + n, 0xaa00 + n));
        put(0x1000, 0x29);
        // And the next command is one again.
        for (at, v) in [(0x555, 0xaa), (0x2aa, 0x55), (0x555, 0xa0), (0x1100, 0x1234)] {
            put(at, v);
        }
        assert!((0..256).all(|n| nor.word(0x2000 + 2 * n) == 0xaa00 + n as u16));
        assert_eq!((nor.word(0x2200), nor.programmed), (0x1234, 257));
    }
}
