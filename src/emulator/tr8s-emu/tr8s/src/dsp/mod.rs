//! The BMC's DSP cluster as the ARM cores see it: 0x41100000 to 0x419FFFFF.
//!
//! Block layout follows roland-plugout-reveng's SYSTEM-8 notes (same chip). See
//! docs/hardware.md for what is confirmed.

mod classes;
mod crew;
mod decode;
mod delay;
mod exec;
pub mod ext_in;
mod live;
mod player;
pub mod usb;
#[cfg(feature = "probe")]
pub(crate) mod shadow;
#[cfg_attr(not(all(target_arch = "aarch64", target_os = "macos")), path = "nojit.rs")]
mod jit;

use decode::{Op, raw, to_raw};
use crew::Crew;
use live::{Links, Round};
use player::Player;
use crate::io::triggers::Assign;
use exec::{Core, DSPS, Outbox, Shared, quant};

pub const BASE: u32 = 0x4110_0000;
pub const END: u32 = 0x41a0_0000;
/// Interrupt number of DSP event 0.
const EVENT_IRQ: usize = 57;
const EVENTS: usize = 30;
/// Envelope block n finishing a ramp or timer.
const EVENT_ENV: usize = 8;
/// A delay memory fill finishing.
const EVENT_FILL: usize = 23;
const ENV_BASE: u32 = 0x414a_0000;
/// Per-DSP registers (0x1000 apart) and program memory (0x100000 apart).
const CONTROL: u32 = 0x4110_4000;
const PROGRAM: u32 = 0x4148_0000;
/// DSPM's program, its loading port and its control word: the seventh, and outside
/// the pattern the other six follow.
const DSPM_PROGRAM: u32 = 0x4126_0000;
const DSPM_LOAD: u32 = 0x4110_2704;
const DSPM_CONTROL: u32 = 0x4110_2310;
/// Where core 1 would post a task for DSPM.
const DSPM_TASK: u32 = 0x4110_2320;
/// The same program memory as the loader reads it back, through page maps that stay one to one.
const PROGRAM_CHECK: std::ops::Range<u32> = 0x36_0000..0x37_0000;
pub const SAMPLE_HZ: u64 = 96_000;

/// How long live sound runs at full pace after a note starts, 5 ms. The programs take 4 to be heard.
const HURRY: u64 = 480;

/// How far live DSPs may fall behind the ARM cores while those leave them alone: 1 ms.
const LAZY: u64 = SAMPLE_HZ / 1000;

/// Ramp lengths in milliseconds by code, measured on a SYSTEM-1 to about 1%.
const RAMP_MS: [u32; 16] = [4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 48, 56, 64, 72, 80, 96];

#[cfg_attr(feature = "probe", derive(Clone, Copy))]
struct Running {
    /// Word index of the entry.
    at: usize,
    dsp: usize,
    from: f32,
    start: u64,
    samples: u64,
    timer: bool,
    interrupt: bool,
}

/// What the firmware has asked of DSPM, the seventh DSP. The emulator doesn't run it: v3.00 gives it a
/// program that does nothing, and only a developer page can post it a task. This shows any other use.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Dspm {
    /// Whether it was switched on.
    pub on: bool,
    /// Whether the program it was switched on with does anything we know of or can't read.
    pub busy: bool,
    /// Tasks posted to it, none of them carried out.
    pub tasks: u64,
}

/// The six DSPs and their data memory.
pub struct Audio {
    /// Whether to run the programs. Off, the cluster is only memory, and far cheaper.
    pub on: bool,
    live: bool,
    /// The share of samples to run while live, up to 1. At least one runs between any two writes, so
    /// that the programs see every trigger.
    pub pace: f64,
    /// Until when every sample runs whatever the pace, because a note has just started.
    hurry: u64,
    /// The last data word set to something, and when: core 1 starts a note by clearing it again a
    /// sample later.
    set: (u32, u64),
    /// Samples owed, or run ahead if negative.
    owed: f64,
    /// Samples run while live.
    ran: u64,
    links: Links,
    /// Threads that help while live.
    crew: Option<Crew>,
    pub player: Player,
    /// The EXT IN sockets.
    pub ext_in: ext_in::ExtIn,
    pub cores: Vec<Core>,
    shared: Vec<Shared>,
    /// What each DSP sent in the last two samples, by turns.
    sent: Vec<[Outbox; 2]>,
    /// Words the last DSP hands to the converters, one array per sample: MIX OUT at 0x6080 and
    /// 0x6081, then ASSIGN OUT 1 to 6 in the pairs at 0x6090, 0x60a0 and 0x60b0.
    pub out: Vec<[f32; 8]>,
    /// Trigger pulses on the ASSIGN OUT jacks, which are the last six of those words.
    pub triggers: Assign,
    /// Sound on its way to a computer and from it.
    pub usb: usb::Stream,
    /// Samples of machine time dealt with so far.
    pub at: u64,
    /// Bank 0 or 1 words to record: DSP, bank, address as the program writes it.
    pub probes: Vec<(usize, usize, usize)>,
    pub probed: Vec<Vec<f32>>,
}

impl Audio {
    /// Whether a note has just started, at most 5 ms ago.
    pub fn note(&self) -> bool {
        self.at < self.hurry
    }
}

/// The whole cluster: the programs with their data, and the registers that control them.
pub struct Dsp {
    pub audio: Box<Audio>,
    /// The window that the ARM cores see, from 0x41100000.
    pub mem: Vec<u32>,
    pub dspm: Dspm,
    running: Vec<Running>,
    /// Event status words; reading then writing zero acknowledges one.
    events: [u32; EVENTS],
    /// Samples since power-on.
    pub sample: u64,
    pub cycles_per_sample: u64,
    pub writes: u64,
    /// How much of the sample store is known.
    store: usize,
    /// Every write as sample, address and value, when asked for.
    pub log: Option<Vec<(u64, u32, u32)>>,
}

/// A stretch of samples during which the ARM cores write nothing.
struct Batch<'a> {
    mem: &'a [u32],
    running: &'a [Running],
}

impl Batch<'_> {
    /// One DSP's share of a sample, once it has received what the others sent before.
    fn sample(&self, at: u64, n: usize, core: &mut Core, shared: &mut Shared) {
        shared.out.clear();
        for r in self.running.iter().filter(|r| !r.timer && r.dsp == n) {
            let to = f32::from_bits(self.mem[r.at + 3]);
            let part = ((at - r.start.min(at)) as f32 / r.samples.max(1) as f32).min(1.0);
            let id = (r.at - word(ENV_BASE + ((n as u32) << 20))) / 4;
            core.params[id] = quant((r.from + (to - r.from) * part) as f64);
        }
        let control = word(CONTROL + (n as u32) * 0x1000);
        if self.mem[control + 0x310 / 4] >> 28 != 3 {
            return;
        }
        let program = word(PROGRAM + ((n as u32) << 20));
        let fetch = |h: usize| (self.mem[program + (h >> 1 & 0x3fff)] >> (16 * (!h & 1))) as u16;
        core.sample(shared, &fetch, self.mem[control + 0x318 / 4]);
    }
}

/// What the last DSP leaves for the converters.
fn heard(last: &Shared) -> [f32; 8] {
    [0x80, 0x81, 0x90, 0x91, 0xa0, 0xa1, 0xb0, 0xb1].map(|i| last.io[i] as f32)
}

/// What the converters give for the EXT IN sockets.
fn plug(shared: &mut Shared, sound: ext_in::Frame) {
    for (word, v) in shared.io[ext_in::WORD..].iter_mut().zip(sound) {
        *word = quant(v as f64);
    }
}

fn word(a: u32) -> usize {
    ((a - BASE) / 4) as usize
}

/// A partial word is written left-aligned to the selected DSP port.
/// DSPM has its own program window and no channel in the audio core array.
fn program_port_base(data: u32) -> Option<u32> {
    match data {
        DSPM_LOAD => Some(DSPM_PROGRAM),
        CONTROL..0x4110_a000 if matches!(data & 0xfff, 0x404 | 0x704) => {
            Some(PROGRAM + (((data - CONTROL) >> 12) << 20))
        }
        _ => None,
    }
}

fn encode_data(value: f64, view: u32) -> u32 {
    match view {
        0 => (value as f32).to_bits(),
        1 => (value * 2_147_483_648.0) as i32 as u32,
        _ => to_raw(value),
    }
}

fn decode_data(v: u32, view: u32) -> f64 {
    match view {
        0 => quant(f32::from_bits(v) as f64),
        1 => quant(v as i32 as f64 / 2_147_483_648.0),
        _ => raw(v),
    }
}

fn duration(control: u32, target: f32) -> (u64, bool) {
    match control >> 26 & 3 {
        // A timer counts samples. The target is the count times 2^-24.
        1 => ((target * 16_777_216.0) as u64, true),
        2 => (RAMP_MS[(control >> 20 & 15) as usize] as u64 * SAMPLE_HZ / 1000, false),
        _ => (0, false),
    }
}

impl Dsp {
    pub fn new(cpu_hz: u64) -> Self {
        Dsp {
            audio: Box::new(Audio {
                on: false,
                live: false,
                pace: 1.0,
                hurry: 0,
                set: (0, 0),
                owed: 0.0,
                ran: 0,
                links: Links::new(),
                crew: None,
                player: Player::default(),
                ext_in: Default::default(),
                cores: (0..DSPS).map(Core::new).collect(),
                shared: (0..DSPS).map(|_| Shared::new()).collect(),
                sent: (0..DSPS).map(|_| Default::default()).collect(),
                out: vec![],
                triggers: Assign::default(),
                usb: Default::default(),
                at: 0,
                probes: vec![],
                probed: vec![],
            }),
            mem: vec![0; word(END)],
            dspm: Dspm::default(),
            running: vec![],
            events: [0; EVENTS],
            sample: 0,
            cycles_per_sample: cpu_hz / SAMPLE_HZ,
            writes: 0,
            store: 0,
            log: None,
        }
    }

    /// Trades exactness in the last bits for speed.
    pub fn set_live(&mut self, live: bool) {
        let audio = &mut *self.audio;
        if live == audio.live || audio.cores.iter().any(|c| c.jit.is_none()) {
            return;
        }
        audio.live = live;
        for n in 0..DSPS {
            // A pair shares the first one's window while live, and gets its own copies back after.
            let (first, second) = (n & !1, n | 1);
            if n == first && !live {
                let copy = audio.shared[first].pair.clone();
                audio.shared[second].pair.copy_from_slice(&copy);
            }
            let window = audio.shared[first].pair.as_mut_ptr();
            let core = &mut audio.cores[n];
            core.window = if live { window } else { std::ptr::null_mut() };
            core.jit.as_mut().unwrap().set_live(live);
        }
    }

    /// Runs the DSPs on three threads while live, or on the caller's alone. `prepare` runs first on each
    /// new thread. The sound is the same.
    pub fn set_crew(&mut self, prepare: Option<fn()>) {
        self.audio.crew = prepare.and_then(Crew::new);
    }

    fn run_audio(&mut self, until: u64, store: &[u8]) {
        let audio = &mut *self.audio;
        if !audio.on {
            audio.at = until;
            return;
        }
        if audio.at >= until {
            return;
        }
        let batch = Batch { mem: &self.mem, running: &self.running };
        if audio.live {
            let due = until - audio.at;
            let pace = if audio.note() { 1.0 } else { audio.pace };
            audio.owed = (audio.owed + due as f64 * pace).clamp(-64.0, due as f64);
            let count = (audio.owed as u64).clamp(1, due);
            audio.owed -= count as f64;
            // Only this thread and the crew use what the round points to, and `run` waits for them.
            let crew = audio.crew.take();
            let round = unsafe { Round::new(batch, store, audio, self.cycles_per_sample, due, count) };
            crew::run(&round, crew.as_ref());
            audio.crew = crew;
            audio.ran += count;
            audio.at = until;
            return;
        }
        while audio.at < until {
            audio.player.sample(&self.mem, store, &audio.cores, &mut audio.shared);
            audio.usb.before(audio.at, &mut audio.shared[DSPS - 1].usb);
            plug(&mut audio.shared[ext_in::DSP], audio.ext_in.next(audio.at));
            for n in 0..DSPS {
                for (from, sent) in audio.sent.iter().enumerate() {
                    audio.shared[n].receive(n, from, &sent[(audio.at + 1) as usize & 1]);
                }
                batch.sample(audio.at, n, &mut audio.cores[n], &mut audio.shared[n]);
            }
            for (shared, sent) in audio.shared.iter_mut().zip(&mut audio.sent) {
                std::mem::swap(&mut shared.out, &mut sent[audio.at as usize & 1]);
            }
            let out = heard(&audio.shared[DSPS - 1]);
            audio.usb.after(&audio.shared[DSPS - 1].usb);
            audio.triggers.sample(audio.at, &out[2..], self.cycles_per_sample);
            audio.out.push(out);
            if audio.probes.is_empty() {
                audio.at += 1;
                continue;
            }
            let row = audio.probes.iter().map(|&(n, bank, at)| {
                let core = &audio.cores[n];
                let i = (at + 1).wrapping_sub(core.t as usize) & 0x7ff;
                match bank {
                    0 => core.bank0[i] as f32,
                    1 => core.bank1[i] as f32,
                    5 => core.bank5[at & 0x3ff] as f32,
                    _ => core.params[at & 0x7ff] as f32,
                }
            });
            audio.probed.push(row.collect());
            audio.at += 1;
        }
    }

    /// Where an address lands in the DSPs' own data memory: the core, its memory, the word there
    /// and the number format of that window.
    fn data_word(audio: &mut Audio, a: u32) -> Option<(&mut f64, u32)> {
        let off = a - BASE;
        if let 0x14000..0x2c000 = off {
            let view = off >> 12 & 3;
            let core = &mut audio.cores[(off as usize >> 14) - 5];
            return (view < 3).then(|| (&mut core.bank5[(off as usize & 0xfff) / 4], view));
        }
        let n = off.checked_sub(0x30_0000)? >> 20;
        let core = audio.cores.get_mut(n as usize)?;
        match off & 0xf_ffff {
            o @ 0..0x6000 => Some((&mut core.bank0[(o as usize & 0x1fff) / 4 & 0x7ff], o >> 13)),
            o @ 0xa_0000..0xa_8000 if o & 15 == 0 => Some((&mut core.params[(o as usize & 0x7fff) / 16], 0)),
            _ => None,
        }
    }

    /// Writes `n` bytes, given left aligned, into the program at `base`, at a byte address.
    fn patch(&mut self, base: u32, at: u32, n: u32, v: u32) {
        let mut core = base
            .checked_sub(PROGRAM)
            .and_then(|off| self.audio.cores.get_mut((off >> 20) as usize));
        for i in 0..n {
            let at = (at + i) & 0xffff;
            let (w, sh) = (word(base) + at as usize / 4, 24 - 8 * (at & 3));
            self.mem[w] = self.mem[w] & !(0xff << sh) | (v >> (24 - 8 * i) & 0xff) << sh;
            if let Some(core) = &mut core {
                core.changed(at as usize / 2);
            }
        }
    }

    /// Whether DSPM's program is only markers, no-ops and an end. Read as the other DSPs' programs are,
    /// which is likely right: it opens and closes as theirs do.
    fn dspm_idles(&self) -> bool {
        let half = |h: usize| (self.mem[word(DSPM_PROGRAM) + (h >> 1 & 0x3fff)] >> (16 * (!h & 1))) as u16;
        let mut pc = 0;
        while pc < 0x8000 {
            let insn = decode::decode(&std::array::from_fn::<u16, 32, _>(|i| half(pc + i)));
            // Markers, f7 in the second unit, do nothing measurable on a SYSTEM-8.
            let nothing = |op: &Op| match op {
                Op::B { w, .. } => w & 0x8ff0 == 0x8f70,
                _ => matches!(op, Op::Halt | Op::Return),
            };
            if insn.bad || !insn.ops.iter().all(|(op, _)| nothing(op)) {
                return false;
            }
            if insn.ops.iter().any(|(op, _)| matches!(op, Op::Halt | Op::Return)) {
                return true;
            }
            pc += insn.len as usize;
        }
        false
    }

    fn env_entry(a: u32) -> Option<(usize, u32)> {
        let n = a.wrapping_sub(ENV_BASE) >> 20;
        (n < 6 && a - ENV_BASE - (n << 20) < 0x8000).then_some((n as usize, a & 15))
    }

    pub fn read(&mut self, a: u32) -> u32 {
        let off = a - BASE;
        if let Some((_, 0)) = Self::env_entry(a) {
            self.settle(word(a));
        }
        if let Some((value, view)) = Self::data_word(&mut self.audio, a) {
            return encode_data(*value, view);
        }
        match off {
            _ if off >= 0x30_0000 && PROGRAM_CHECK.contains(&(0x30_0000 | off & 0xf_ffff)) => {
                self.mem[word(a + 0x2_0000)]
            }
            0x300..0x378 => self.events[(off as usize - 0x300) / 4],
            _ => self.mem[word(a)],
        }
    }

    pub fn write(&mut self, a: u32, v: u32) {
        self.writes += 1;
        if let Some(log) = &mut self.log {
            log.push((self.sample, a, v));
        }
        let w = word(a);
        if let Some((value, view)) = Self::data_word(&mut self.audio, a) {
            *value = decode_data(v, view);
            let audio = &mut self.audio;
            if v != 0 {
                audio.set = (a, self.sample);
            } else if audio.set.0 == a && self.sample <= audio.set.1 + 8 {
                audio.hurry = self.sample + HURRY;
            }
        }
        if let Some(base) = program_port_base(a) {
            let command = self.mem[w - 1];
            // The +404 port takes a float immediate, +704 takes raw program bytes.
            let bits = if a & 0xfff == 0x404 {
                to_raw(f32::from_bits(v) as f64)
            } else {
                v
            };
            self.patch(base, command & 0xffff, command >> 28, bits);
        }
        match a {
            DSPM_CONTROL => {
                let on = v >> 28 == 3;
                self.dspm = Dspm { on, busy: on && !self.dspm_idles(), ..self.dspm };
            }
            DSPM_TASK if v >> 24 & 0x7f != 0 => self.dspm.tasks += 1,
            _ => {}
        }
        if a >= PROGRAM && (a - PROGRAM) & 0xf_ffff < 0x1_0000 {
            let half = ((a - PROGRAM) & 0xffff) as usize / 2;
            if let Some(core) = self.audio.cores.get_mut((a - PROGRAM) as usize >> 20) {
                core.changed(half);
                core.changed(half + 1);
            }
        }
        match a - BASE {
            // Cluster reset and the delay memory fills: bit 31 reads back clear when done.
            0x0c => self.mem[w] = v & 0x7fff_ffff,
            0x44 | 0x54 => {
                self.mem[w] = v & 0x7fff_ffff;
                if v >> 28 & 1 == 1 {
                    self.raise(EVENT_FILL, 1);
                }
                // Fills are only ever zeros over all that is used.
                if v >> 30 == 3 {
                    for core in &mut self.audio.cores {
                        core.delay.clear((a - BASE == 0x44) as usize);
                    }
                }
            }
            o @ 0x300..0x378 => self.events[(o as usize - 0x300) / 4] = v,
            _ => {
                self.mem[w] = v;
                self.audio.player.write(&self.mem, self.store, a, v);
                if let Some((dsp, memory, at)) = delay::entry(a) {
                    self.audio.cores[dsp].delay.set(memory, at, v);
                }
                if let Some((dsp, 0xc)) = Self::env_entry(a) {
                    self.start(dsp, w - 3);
                }
            }
        }
    }

    /// An envelope entry's target was written: +0 value, +8 control, +0xC target.
    fn start(&mut self, dsp: usize, at: usize) {
        self.running.retain(|r| r.at != at);
        let control = self.mem[at + 2];
        let interrupt = control >> 24 & 1 == 1;
        let target = f32::from_bits(self.mem[at + 3]);
        let (samples, timer) = duration(control, target);
        let id = (at - word(ENV_BASE + ((dsp as u32) << 20))) / 4;
        self.settle(at);
        let from = self.audio.cores[dsp].params[id] as f32;
        self.running.push(Running { at, dsp, from, start: self.sample, samples, timer, interrupt });
        if samples == 0 {
            self.finish(self.running.len() - 1);
        }
    }

    fn settle(&mut self, at: usize) {
        if let Some(r) = self.running.iter().find(|r| r.at == at && !r.timer) {
            let to = f32::from_bits(self.mem[at + 3]);
            let part = (self.sample - r.start) as f32 / r.samples as f32;
            let v = r.from + (to - r.from) * part.min(1.0);
            let id = (at - word(ENV_BASE + ((r.dsp as u32) << 20))) / 4;
            self.audio.cores[r.dsp].params[id] = v as f64;
        }
    }

    fn finish(&mut self, i: usize) {
        let r = self.running.swap_remove(i);
        if !r.timer {
            self.mem[r.at] = self.mem[r.at + 3];
            let id = (r.at - word(ENV_BASE + ((r.dsp as u32) << 20))) / 4;
            self.audio.cores[r.dsp].params[id] = f32::from_bits(self.mem[r.at]) as f64;
        }
        // The done state the firmware tests for.
        self.mem[r.at + 2] = self.mem[r.at + 2] & !(7 << 25) | 6 << 25;
        if r.interrupt {
            self.raise(EVENT_ENV + r.dsp, 1);
        }
    }

    fn raise(&mut self, event: usize, status: u32) {
        self.events[event] = status;
    }

    /// `store` is what is known of the sample store.
    pub fn poll(&mut self, now: u64, store: &[u8]) {
        self.store = store.len();
        self.sample = now / self.cycles_per_sample;
        self.run_audio(self.sample, store);
        let mut i = 0;
        while i < self.running.len() {
            if self.sample >= self.running[i].start + self.running[i].samples {
                self.finish(i);
            } else {
                i += 1;
            }
        }
    }

    /// Whether nothing yet depends on the samples up to now. Live DSPs then do more of them at once later, which
    /// changes nothing in the sound and is much quicker: one at a time can't be shared among threads.
    pub fn can_wait(&self, now: u64) -> bool {
        self.audio.live && now < self.next_event() && now / self.cycles_per_sample < self.audio.at + LAZY
    }

    pub fn next_event(&self) -> u64 {
        self.running.iter().map(|r| (r.start + r.samples) * self.cycles_per_sample).min().unwrap_or(u64::MAX)
    }

    pub fn irqs(&self) -> impl Iterator<Item = (usize, bool)> {
        let mask = self.mem[0x200 / 4];
        self.events.iter().enumerate().map(move |(n, &s)| (EVENT_IRQ + n, s != 0 && mask >> n & 1 == 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DSP cluster whose DSPM is loaded with these words, the last halfword through the loading port as
    /// core 1 does, and switched on.
    fn dspm(words: &[u32], last: u32) -> Dsp {
        let mut dsp = Dsp::new(180_000_000);
        dsp.write(DSPM_LOAD - 4, 2 << 28 | 4 * words.len() as u32);
        dsp.write(DSPM_LOAD, last);
        for (i, &v) in words.iter().enumerate() {
            dsp.write(DSPM_PROGRAM + 4 * i as u32, v);
        }
        dsp.write(DSPM_CONTROL, 0x3200_0000);
        dsp
    }

    #[test]
    fn dspm_loads_through_its_own_port() {
        let mut dsp = dspm(&[0x0a02_ff70, 0x0001_0001], 0x1234_0000);
        assert_eq!([0, 4, 8].map(|at| dsp.read(DSPM_PROGRAM + at)), [0x0a02_ff70, 0x0001_0001, 0x1234_0000]);
        // Nothing of it lands in the other six.
        assert!((0..6).all(|n| dsp.read(PROGRAM + (n << 20) + 8) == 0));
    }

    #[test]
    fn dspm_is_only_idle_with_a_program_that_does_nothing() {
        assert_eq!(dspm(&[0x0a02_ff70, 0x0001_0001], 0).dspm, Dspm { on: true, busy: false, tasks: 0 });
        // A load from memory, and a class nobody knows.
        assert!(dspm(&[0x0c03_0fe0, 0x4000_0001], 0).dspm.busy);
        assert!(dspm(&[0xffe2_0000], 0).dspm.busy);
    }

    #[test]
    fn dspm_tasks_are_counted() {
        let mut dsp = dspm(&[], 0);
        dsp.write(DSPM_TASK, 0x0200_0007);
        assert_eq!(dsp.dspm.tasks, 1);
    }
}

