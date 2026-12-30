//! What the DSPs know of the registers, and when. The firmware's writes wait here with their sample until the
//! DSPs get there, so that live ones can do many samples at once however often it writes: a new kit takes
//! tens of thousands of writes.

use super::exec::Core;
use super::live::PAIRS;
use super::player::Player;
use super::{
    CONTROL, PROGRAM, Running, arm, data_place, decode_data, delay, done, env_entry, param, patch, program_port_base,
    word,
};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Registers. Threads share them, though each pair of DSPs only looks at its own.
pub struct Words(Vec<AtomicU32>);

impl Words {
    pub fn new(n: usize) -> Words {
        Words((0..n).map(|_| AtomicU32::new(0)).collect())
    }

    #[inline(always)]
    pub fn get(&self, w: usize) -> u32 {
        self.0[w].load(Relaxed)
    }

    #[inline(always)]
    pub fn set(&self, w: usize, v: u32) {
        self.0[w].store(v, Relaxed);
    }

    /// A voice's block of registers.
    #[inline(always)]
    pub fn eight(&self, w: usize) -> [u32; 8] {
        let words = &self.0[w..][..8];
        std::array::from_fn(|i| words[i].load(Relaxed))
    }

    pub fn iter(&self) -> impl Iterator<Item = u32> {
        self.0.iter().map(|w| w.load(Relaxed))
    }
}

/// Something the firmware did to the DSPs.
#[derive(Clone, Copy)]
pub struct Event {
    pub sample: u64,
    /// The pairs it is for, a bit each.
    pairs: u8,
    what: What,
}

#[derive(Clone, Copy)]
enum What {
    Write(u32, u32),
    /// It read an envelope's value, which brings that up to date.
    Look(u32),
}

/// The pairs that a register belongs to.
fn owners(a: u32) -> u8 {
    let off = a - super::BASE;
    let of = |dsp: u32| if dsp < 6 { 1 << (dsp / 2) } else { 0 };
    if let Some(at) = data_place(a) {
        return of(at.dsp as u32);
    }
    match off {
        0x44 | 0x54 => (1 << PAIRS) - 1,
        _ if (CONTROL..CONTROL + 0x6000).contains(&a) => of((a - CONTROL) >> 12),
        // The recordings player is the first pair's.
        0x8_0000..0xd_0000 => 1,
        0x30_0000.. => of((off - 0x30_0000) >> 20),
        _ => 0,
    }
}

/// A pair's envelopes, and how many of the events it has dealt with.
#[derive(Default)]
pub struct Part {
    pub running: Vec<Running>,
    /// No envelope ends before this sample.
    due: u64,
    next: usize,
}

pub struct Side {
    pub mem: Words,
    pub events: Vec<Event>,
    pub parts: [Part; PAIRS],
}

impl Side {
    pub fn new(words: usize) -> Side {
        Side { mem: Words::new(words), events: vec![], parts: Default::default() }
    }

    fn add(&mut self, sample: u64, a: u32, what: What) {
        let pairs = owners(a);
        if pairs != 0 {
            self.events.push(Event { sample, pairs, what });
        }
    }

    pub fn write(&mut self, sample: u64, a: u32, v: u32) {
        self.add(sample, a, What::Write(a, v));
    }

    pub fn look(&mut self, sample: u64, a: u32) {
        self.add(sample, a, What::Look(a));
    }

    /// Forgets the events, which every pair has dealt with.
    pub fn clear(&mut self) {
        self.events.clear();
        self.parts.iter_mut().for_each(|p| p.next = 0);
    }
}

impl Part {
    /// Brings a pair's two DSPs to where they are when `sample` begins. `player` is for the first pair, and `store`
    /// how much of the sample store is known.
    pub fn reach(
        &mut self, sample: u64, pair: usize, mem: &Words, events: &[Event], cores: &mut [Core], mut player: Option<&mut Player>, store: usize,
    ) {
        while let Some(e) = events.get(self.next).filter(|e| e.sample <= sample) {
            self.next += 1;
            if e.pairs >> pair & 1 == 1 {
                self.finish(e.sample, mem, cores);
                match e.what {
                    What::Write(a, v) => self.write(e.sample, a, v, mem, cores, player.as_deref_mut(), store),
                    What::Look(a) => self.look(e.sample, word(a), mem, cores),
                }
            }
        }
        self.finish(sample, mem, cores);
    }

    fn write(&mut self, sample: u64, a: u32, v: u32, mem: &Words, cores: &mut [Core], player: Option<&mut Player>, store: usize) {
        let w = word(a);
        if let Some(at) = data_place(a) {
            *at.of(&mut cores[at.dsp % 2]) = decode_data(v, at.view);
        }
        if let Some(base) = program_port_base(a).filter(|&base| base >= PROGRAM) {
            let core = &mut cores[((base - PROGRAM) >> 20) as usize % 2];
            patch(mem, base, a, v, |half| core.changed(half));
        }
        if a >= PROGRAM && (a - PROGRAM) & 0xf_ffff < 0x1_0000 && mem.get(w) != v {
            // Much of a new kit's program is what was there before, and translating it again takes long.
            let (core, half) = (&mut cores[((a - PROGRAM) >> 20) as usize % 2], ((a - PROGRAM) & 0xffff) as usize / 2);
            core.changed(half);
            core.changed(half + 1);
        }
        if let 0x44 | 0x54 = a - super::BASE {
            // Fills are only ever zeros over all that is used.
            if v >> 30 == 3 {
                cores.iter_mut().for_each(|c| c.delay.clear((a - super::BASE == 0x44) as usize));
            }
            return;
        }
        mem.set(w, v);
        if let Some(player) = player {
            player.write(mem, store, a, v);
        }
        if let Some((dsp, memory, at)) = delay::entry(a) {
            cores[dsp % 2].delay.set(memory, at, v);
        }
        if let Some((dsp, 0xc)) = env_entry(a) {
            let from = cores[dsp % 2].params[param(dsp, w - 3)] as f32;
            if let Some(i) = arm(mem, &mut self.running, dsp, w - 3, sample, from) {
                self.end(i, mem, cores);
            } else if let Some(r) = self.running.last() {
                self.due = self.due.min(r.start + r.samples);
            }
        }
    }

    fn look(&mut self, sample: u64, at: usize, mem: &Words, cores: &mut [Core]) {
        if let Some(r) = self.running.iter().find(|r| r.at == at && !r.timer) {
            let to = f32::from_bits(mem.get(at + 3));
            let part = (sample - r.start) as f32 / r.samples as f32;
            let v = r.from + (to - r.from) * part.min(1.0);
            cores[r.dsp % 2].params[param(r.dsp, at)] = v as f64;
        }
    }

    /// Ends the envelopes that are over.
    fn finish(&mut self, sample: u64, mem: &Words, cores: &mut [Core]) {
        if sample < self.due {
            return;
        }
        let mut i = 0;
        while i < self.running.len() {
            if sample >= self.running[i].start + self.running[i].samples {
                self.end(i, mem, cores);
            } else {
                i += 1;
            }
        }
        self.due = self.running.iter().map(|r| r.start + r.samples).min().unwrap_or(u64::MAX);
    }

    fn end(&mut self, i: usize, mem: &Words, cores: &mut [Core]) {
        let r = done(mem, &mut self.running, i);
        if !r.timer {
            cores[r.dsp % 2].params[param(r.dsp, r.at)] = f32::from_bits(mem.get(r.at)) as f64;
        }
    }
}
