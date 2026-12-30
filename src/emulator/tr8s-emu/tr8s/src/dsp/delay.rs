//! Delay memory: two external memories a DSP reaches only through its bank 2, once a sample.
//!
//! A table for each says which words of bank 2 are written to which address and which are read from
//! where. An instruction can ask for more reads, at addresses it works out. Addresses move back one
//! word a sample, so a fixed address between two writes is a fixed delay.

const TABLES: u32 = 0x4144_0000;
const TABLE: u32 = 0x4000;
/// Entries of a table. The firmware uses at most 0x2a.
const ENTRIES: usize = 0x200;
/// Words of each memory. The firmware's addresses stay below 0x20000 and 0x500000.
const SIZES: [usize; 2] = [1 << 17, 1 << 23];
/// The address of entries that are switched off.
const OFF: u32 = 0x7f_ffff;

#[derive(Clone, Copy)]
pub struct Tap {
    /// Whether it reads the large memory.
    pub large: bool,
    /// The first of the words of bank 2 it fills.
    pub to: usize,
    /// In units of 16384 words.
    pub address: f64,
}

struct Line {
    write: bool,
    address: usize,
    word: usize,
}

#[derive(Default)]
struct Memory {
    table: Vec<[u32; 2]>,
    /// The entries in use, worked out again before a sample if the table has changed: a new kit writes thousands of words.
    lines: Vec<Line>,
    changed: bool,
    words: Vec<f32>,
}

#[derive(Default)]
pub struct Delay {
    memories: [Memory; 2],
    pub taps: Vec<Tap>,
}

/// The DSP, memory and word of its table that an address belongs to.
pub fn entry(a: u32) -> Option<(usize, usize, usize)> {
    let off = a.checked_sub(TABLES)?;
    let (at, size) = (off & 0xf_ffff, 8 * ENTRIES as u32);
    (off >> 20 < 6 && at < 2 * TABLE && at % TABLE < size)
        .then_some(((off >> 20) as usize, (at / TABLE) as usize, (at % TABLE / 4) as usize))
}

impl Memory {
    fn list(&mut self) {
        self.changed = false;
        self.lines.clear();
        let used = self.table.iter().filter(|e| **e != [0; 2] && e[0] & OFF != OFF);
        self.lines.extend(used.map(|e| Line {
            write: e[0] >> 31 == 1,
            address: (e[0] & OFF) as usize,
            word: (e[1] >> 20 & 0x1fff) as usize,
        }));
    }
}

impl Delay {
    pub fn set(&mut self, memory: usize, at: usize, v: u32) {
        let m = &mut self.memories[memory];
        if m.table.is_empty() {
            if v == 0 {
                return;
            }
            m.table = vec![[0; 2]; ENTRIES];
            m.words = vec![0.0; SIZES[memory]];
        }
        m.changed |= m.table[at / 2][at & 1] != v;
        m.table[at / 2][at & 1] = v;
    }

    pub fn clear(&mut self, memory: usize) {
        self.memories[memory].words.fill(0.0);
    }

    /// Moves what the DSP left in its page of bank 2 out, and what it reads in two samples in.
    pub fn sample(&mut self, t: u64, page: &mut [f64]) {
        for m in &mut self.memories {
            if m.changed {
                m.list();
            }
            let last = m.words.len().wrapping_sub(1);
            let place = |a: usize| (a as u64).wrapping_sub(t) as usize & last;
            for l in m.lines.iter().filter(|l| l.write) {
                m.words[place(l.address)] = page[l.word] as f32;
            }
            for l in m.lines.iter().filter(|l| !l.write) {
                page[l.word] = m.words[place(l.address)] as f64;
            }
        }
        for tap in self.taps.drain(..) {
            let words = &self.memories[tap.large as usize].words;
            let at = tap.address * 16384.0;
            let whole = at.floor();
            let read = |i: i64| match words.len() {
                0 => 0.0,
                n => words[(whole as i64 + i).wrapping_sub(t as i64) as usize & (n - 1)] as f64,
            };
            let part = ((at - whole) * 64.0).floor() / 64.0;
            for (i, v) in [read(0), read(1), part].into_iter().enumerate() {
                page[tap.to + i & 0x1fff] = v;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays one click through bank 2 and says when each of the words read had it.
    fn click(delay: &mut Delay, tap: Option<Tap>, word: usize) -> Vec<u64> {
        let mut pages = [vec![0.0; 0x2000], vec![0.0; 0x2000]];
        let mut heard = vec![];
        for t in 1000..1200 {
            let page = &mut pages[t as usize & 1];
            if page[word] != 0.0 {
                heard.push(t - 1000);
            }
            page[0] = if t == 1000 { 1.0 } else { 0.0 };
            delay.taps.extend(tap);
            delay.sample(t, page);
        }
        heard
    }

    #[test]
    fn a_fixed_read_is_a_fixed_delay() {
        let mut delay = Delay::default();
        for (at, v) in [(2, 0x8000_0010), (4, 0x0000_0050), (5, 0x0050_0040)] {
            delay.set(0, at, v);
        }
        assert_eq!(click(&mut delay, None, 5), [0x40 + 2]);
    }

    #[test]
    fn a_tap_reads_two_neighbours_and_the_part_between() {
        let mut delay = Delay::default();
        delay.set(1, 2, 0x8040_0000);
        let tap = Tap { large: true, to: 1, address: 256.0 + 100.5 / 16384.0 };
        assert_eq!(click(&mut delay, Some(tap), 1), [102]);
        delay.clear(1);
        assert_eq!(click(&mut delay, Some(tap), 2), [103]);
        let mut page = vec![0.0; 0x2000];
        delay.taps.push(tap);
        delay.sample(0, &mut page);
        assert_eq!(page[3], 0.5);
    }

    #[test]
    fn tables_are_found_by_address() {
        assert_eq!(entry(0x4154_0018), Some((1, 0, 6)));
        assert_eq!(entry(0x4184_4014), Some((4, 1, 5)));
        assert_eq!(entry(0x4144_8000), None);
        assert_eq!(entry(0x4140_0000), None);
    }
}
