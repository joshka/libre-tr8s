//! Translates DSP programs to ARM64 code, so that sound can keep up with real time.
//!
//! A block is a straight run of instructions up to the first that can jump. The interpreter in
//! `exec.rs` stays the reference: whatever isn't handled here, and any sum that leaves the number
//! range, calls it for that one instruction. `--no-jit` runs everything there.
//!
//! Registers while a block runs: d8 to d23 hold r0 to r7 and their new values, which change places
//! instead of being copied (`Asm::regs`), d24 512.0, w13 to w16 address registers 4 to 7, with the
//! sample count already taken from 5, x19 the core, x20 to x23 banks 0, 1, 5 and 6, x24 the rounding
//! table, x25 what lies between the DSPs, x26 this DSP's bus, w27 the flags, w28 minus the sample count
//! and w29 where the block goes next. Between blocks r0 to r7 are in d8 to d15. Blocks jump straight to
//! one another through a table of addresses.

use super::decode::{Insn, Op, Sum, Term};
use super::exec::{Core, KEEP, Shared};
use std::ffi::c_void;
use std::mem::offset_of;

/// Bytes of code a core can hold before it starts over.
const ARENA: usize = 16 << 20;
/// Instructions in one block, at most.
const LONGEST: usize = 256;

unsafe extern "C" {
    fn mmap(at: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut c_void;
    fn munmap(at: *mut c_void, len: usize) -> i32;
    fn pthread_jit_write_protect_np(on: i32);
    fn sys_icache_invalidate(at: *mut c_void, len: usize);
}

/// How a block ended, in bits 16 and up of what it returns; the target is below.
pub const GO: u32 = 0;
pub const CALL: u32 = 1;
pub const RETURN: u32 = 2;
pub const HALT: u32 = 3;

pub struct Block {
    /// The code points into these.
    _insns: Vec<Box<Insn>>,
}

pub struct Jit {
    arena: *mut u8,
    used: usize,
    /// Where the ways in and out end and blocks begin.
    fixed: usize,
    leave: usize,
    /// Address of each block by its first halfword, or 0.
    table: Vec<usize>,
    /// Leaves out the DSPs' rounding, and lets bus words arrive at once where that saves a call.
    live: bool,
    pub blocks: Vec<Option<Box<Block>>>,
    /// Start and end of every block, for dropping those a program change touches.
    spans: Vec<(usize, usize)>,
}

// The arena belongs to one core, which one thread runs at a time.
unsafe impl Send for Jit {}

impl Drop for Jit {
    fn drop(&mut self) {
        unsafe { munmap(self.arena as *mut c_void, ARENA) };
    }
}

impl Jit {
    /// Nothing if the system won't give out memory for code.
    pub fn new() -> Option<Jit> {
        // Read, write and execute; private, anonymous and MAP_JIT.
        let arena = unsafe { mmap(std::ptr::null_mut(), ARENA, 7, 0x1802, -1, 0) };
        if arena as isize == -1 {
            return None;
        }
        let blocks = (0..0x8000).map(|_| None).collect();
        let mut jit = Jit { arena: arena as *mut u8, used: 0, fixed: 0, leave: 0, table: vec![0; 0x8000], live: false, blocks, spans: vec![] };
        jit.place(&enter());
        jit.leave = jit.place(&leave());
        jit.fixed = jit.used;
        Some(jit)
    }

    pub fn set_live(&mut self, live: bool) {
        if self.live != live {
            self.live = live;
            self.forget();
        }
    }

    fn forget(&mut self) {
        self.used = self.fixed;
        self.spans.clear();
        self.blocks.iter_mut().for_each(|b| *b = None);
        self.table.fill(0);
    }

    /// Copies code into the arena and returns its address.
    fn place(&mut self, words: &[u32]) -> usize {
        let bytes = words.len() * 4;
        let code = unsafe {
            let at = self.arena.add(self.used);
            pthread_jit_write_protect_np(0);
            std::ptr::copy_nonoverlapping(words.as_ptr() as *const u8, at, bytes);
            pthread_jit_write_protect_np(1);
            sys_icache_invalidate(at as *mut c_void, bytes);
            at as usize
        };
        self.used += bytes.next_multiple_of(16);
        code
    }

    /// Runs from the block at `pc` until the sample ends or a block is missing. Returns how it
    /// ended, with the address of the missing block below.
    ///
    /// # Safety
    /// `core` and `shared` must be valid and otherwise unused until this returns.
    pub unsafe fn run(&self, pc: usize, core: *mut Core, shared: *mut Shared) -> u32 {
        unsafe {
            let f: extern "C" fn(*mut Core, *mut Shared, *mut f64, *mut f64, *mut f64, *mut f64, *const f64, usize) -> u32 =
                std::mem::transmute(self.arena);
            let c = &mut *core;
            (c.table, c.leave) = (self.table.as_ptr(), self.leave);
            let (b0, b1, b5, b6) = (c.bank0.as_mut_ptr(), c.bank1.as_mut_ptr(), c.bank5.as_mut_ptr(), c.params.as_mut_ptr());
            let bus = (*shared).bus.as_ptr();
            f(core, shared, b0, b1, b5, b6, bus, self.table[pc])
        }
    }

    pub fn changed(&mut self, at: usize) {
        let (blocks, table) = (&mut self.blocks, &mut self.table);
        self.spans.retain(|&(from, to)| {
            let hit = (from..to).contains(&at);
            if hit {
                blocks[from] = None;
                table[from] = 0;
            }
            !hit
        });
    }

    /// Translates the block at `pc`; none if its first instruction isn't known.
    pub fn compile(&mut self, dsp: usize, pc: usize, mut fetch: impl FnMut(usize) -> Box<Insn>) -> bool {
        let mut insns = vec![];
        let mut end = pc;
        while insns.len() < LONGEST {
            let insn = fetch(end);
            if insn.bad {
                break;
            }
            end += insn.len as usize;
            let last = insn.ops.iter().any(|o| matches!(o.0, Op::Jump { .. } | Op::Return | Op::Halt));
            insns.push(insn);
            if last {
                break;
            }
        }
        if insns.is_empty() {
            return false;
        }
        let words = translate(pc, end, &insns, self.live, dsp);
        if self.used + words.len() * 4 > ARENA {
            self.forget();
        }
        self.table[pc] = self.place(&words);
        self.spans.push((pc, end));
        self.blocks[pc] = Some(Box::new(Block { _insns: insns }));
        true
    }
}

extern "C" fn step(core: *mut Core, shared: *mut Shared, insn: *const Insn, pc: u64) -> u32 {
    let (core, shared, insn) = unsafe { (&mut *core, &mut *shared, &*insn) };
    core.step(shared, insn, pc as usize)
}

extern "C" fn load(core: *mut Core, shared: *mut Shared, bank: u32, at: u32) -> f64 {
    unsafe { (*core).load(&*shared, bank as usize, at as usize & 0x1fff) }
}

extern "C" fn store(core: *mut Core, shared: *mut Shared, bank: u32, at: u32, v: f64) {
    unsafe { (*core).store(&mut *shared, bank as usize, at as usize & 0x1fff, v) }
}

extern "C" fn address(core: *mut Core, _: *mut Shared, h: u32, _: u32, v: f64) {
    unsafe { (*core).set_address(h as usize, super::exec::modulo(v, 512.0)) }
}

extern "C" fn silence(core: *mut Core) {
    unsafe { (*core).silence() }
}

extern "C" fn outcome(core: *mut Core, _: *mut Shared, w: u32, _: u32, y: f64) {
    unsafe { (*core).outcome(w as u16, y) }
}

extern "C" fn tap(core: *mut Core, _: *mut Shared, large: u32, to: u32, address: f64) {
    unsafe { (*core).tap(large != 0, to as usize, address) }
}

const SP: u32 = 31;
const CORE: u32 = 19;
const SHARED: u32 = 25;
const FLAGS: u32 = 27;
const TIME: u32 = 28;
const EXIT: u32 = 29;
/// Address register 4; 5 to 7 follow.
const BASES: u32 = 13;

// Condition codes.
const EQ: u32 = 0;
const NE: u32 = 1;
const MI: u32 = 4;
const PL: u32 = 5;
const LS: u32 = 9;
const GE: u32 = 10;

/// Where r0 to r7 are between blocks.
const HOME: [u32; 8] = [8, 9, 10, 11, 12, 13, 14, 15];

#[derive(Default)]
struct Asm {
    code: Vec<u32>,
    /// Where r0 to r7 are now, and where the running instruction puts the new values of some.
    regs: [u32; 8],
    new: [Option<u32>; 8],
    live: bool,
    dsp: usize,
    constants: Vec<(usize, u64)>,
}

impl Asm {
    /// Places the constants and gives up the code.
    fn finish(mut self) -> Vec<u32> {
        let a = &mut self;
        if a.here() % 2 == 1 {
            a.put(0);
        }
        let mut placed: std::collections::HashMap<u64, usize> = Default::default();
        for (from, v) in std::mem::take(&mut a.constants) {
            let to = *placed.entry(v).or_insert_with(|| {
                a.code.extend([v as u32, (v >> 32) as u32]);
                a.code.len() - 2
            });
            a.code[from] |= ((to - from) as u32 & 0x7ffff) << 5;
        }
        self.code
    }

    /// Goes on to the next block, or out if the sample is over or that block isn't there.
    fn follow(&mut self, last: &Insn, count: u32, next: u64) {
        let has = |f: &dyn Fn(&Op) -> bool| last.ops.iter().any(|o| f(&o.0));
        let (calls, returns) = (has(&|o| matches!(o, Op::Jump { call: true, .. })), has(&|o| *o == Op::Return));
        let mut out = vec![];
        self.ldr_w(9, offset_of!(Core, budget));
        self.put(0x7100_0000 | count << 10 | 9 << 5 | 9); // subs w9, w9, #count
        self.str_w(9, offset_of!(Core, budget));
        out.push(self.on(MI));
        if has(&|o| *o == Op::Halt) {
            // Bit 17 is in both RETURN and HALT, and in neither of the others.
            out.push(self.on_bit(EXIT, 17, true));
        }
        if calls {
            let straight = self.on_bit(EXIT, 16, false);
            self.ldr_w(9, offset_of!(Core, depth));
            self.put(0x1100_0400 | 9 << 5 | 10); // add w10, w9, #1
            self.put(0x1200_0800 | 10 << 5 | 10); // and w10, w10, #7
            self.str_w(10, offset_of!(Core, depth));
            self.put(0x9100_0000 | (offset_of!(Core, stack) as u32) << 10 | CORE << 5 | 11);
            self.mov(12, next);
            self.put(0xb820_7800 | 9 << 16 | 11 << 5 | 12); // str w12, [x11, x9, lsl #2]
            let here = self.here();
            self.aim(straight, here);
        }
        if returns {
            let straight = self.on_bit(EXIT, 17, false);
            self.ldr_w(9, offset_of!(Core, depth));
            // At depth 0 the sample is over.
            self.put(0x3400_0000 | 9); // cbz w9
            out.push(self.here() - 1);
            self.put(0x5100_0400 | 9 << 5 | 9); // sub w9, w9, #1
            self.str_w(9, offset_of!(Core, depth));
            self.put(0x9100_0000 | (offset_of!(Core, stack) as u32) << 10 | CORE << 5 | 11);
            self.put(0xb860_7800 | 9 << 16 | 11 << 5 | EXIT); // ldr w29, [x11, x9, lsl #2]
            let here = self.here();
            self.aim(straight, here);
        }
        self.put(0x1200_3800 | EXIT << 5 | EXIT); // and w29, w29, #0x7fff
        self.put(0xf940_0000 | (offset_of!(Core, table) as u32 / 8) << 10 | CORE << 5 | 10);
        self.put(0xf860_7800 | EXIT << 16 | 10 << 5 | 9); // ldr x9, [x10, x29, lsl #3]
        self.put(0xb400_0000 | 9); // cbz x9
        out.push(self.here() - 1);
        self.put(0xd61f_0000 | 9 << 5); // br x9
        self.land(out);
        self.put(0xf940_0000 | (offset_of!(Core, leave) as u32 / 8) << 10 | CORE << 5 | 9);
        self.put(0xd61f_0000 | 9 << 5);
    }

    fn put(&mut self, w: u32) {
        self.code.push(w);
    }

    fn here(&self) -> usize {
        self.code.len()
    }

    /// Points the branch at `from` to `to`.
    fn aim(&mut self, from: usize, to: usize) {
        let by = (to as i64 - from as i64) as u32;
        let w = &mut self.code[from];
        *w |= match *w >> 24 {
            0x36 | 0x37 => (by & 0x3fff) << 5,
            0x54 | 0x34 | 0xb4 => (by & 0x7ffff) << 5,
            _ => by & 0x3ff_ffff,
        };
    }

    fn land(&mut self, branches: Vec<usize>) {
        let to = self.here();
        for b in branches {
            self.aim(b, to);
        }
    }

    /// A branch to be aimed, taken when a bit of a register equals `set`.
    fn on_bit(&mut self, reg: u32, bit: u32, set: bool) -> usize {
        self.put(0x3600_0000 | (set as u32) << 24 | bit << 19 | reg);
        self.here() - 1
    }

    fn on(&mut self, condition: u32) -> usize {
        self.put(0x5400_0000 | condition);
        self.here() - 1
    }

    fn jump(&mut self) -> usize {
        self.put(0x1400_0000);
        self.here() - 1
    }

    fn mov(&mut self, x: u32, v: u64) {
        self.put(0xd280_0000 | (v as u32 & 0xffff) << 5 | x);
        for i in 1..4 {
            let part = (v >> (16 * i)) as u32 & 0xffff;
            if part != 0 {
                self.put(0xf280_0000 | i << 21 | part << 5 | x);
            }
        }
    }

    fn constant(&mut self, d: u32, v: f64) {
        self.constants.push((self.here(), v.to_bits()));
        self.put(0x5c00_0000 | d);
    }

    fn fp2(&mut self, op: u32, d: u32, n: u32, m: u32) {
        self.put(op | m << 16 | n << 5 | d);
    }

    fn fp1(&mut self, op: u32, d: u32, n: u32) {
        self.put(op | n << 5 | d);
    }

    /// Doubles at a byte offset from a pointer.
    fn ldr(&mut self, d: u32, x: u32, at: usize) {
        self.put(0xfd40_0000 | (at as u32 / 8) << 10 | x << 5 | d);
    }

    fn str(&mut self, d: u32, x: u32, at: usize) {
        self.put(0xfd00_0000 | (at as u32 / 8) << 10 | x << 5 | d);
    }

    /// 32-bit words of the core.
    fn ldr_w(&mut self, w: u32, at: usize) {
        self.put(0xb940_0000 | (at as u32 / 4) << 10 | CORE << 5 | w);
    }

    fn str_w(&mut self, w: u32, at: usize) {
        self.put(0xb900_0000 | (at as u32 / 4) << 10 | CORE << 5 | w);
    }

    fn call(&mut self, f: usize) {
        self.put(0xaa00_03e0 | CORE << 16);
        self.put(0xaa00_03e1 | SHARED << 16);
        self.mov(8, f as u64);
        self.put(0xd63f_0000 | 8 << 5);
    }

    /// d0 modulo a power of two.
    fn modulo(&mut self, m: f64) {
        self.constant(3, 1.0 / m);
        self.fp2(FMUL, 3, 0, 3);
        self.fp1(FLOOR, 3, 3);
        self.constant(4, m);
        self.fp2(FMUL, 3, 3, 4);
        self.fp2(FSUB, 0, 0, 3);
    }

    /// Where a register's value is.
    fn r(&self, r: u8) -> u32 {
        self.regs[r as usize & 7]
    }

    /// Where its new value goes.
    fn target(&mut self, r: u8) -> u32 {
        let r = r as usize & 7;
        if self.new[r].is_none() {
            // Eight old values and at most eight new ones.
            self.new[r] = (8..24).find(|d| !self.regs.contains(d) && !self.new.contains(&Some(*d)));
        }
        self.new[r].unwrap()
    }

    /// The new values become the current ones.
    fn commit(&mut self) {
        for (r, new) in self.regs.iter_mut().zip(&mut self.new) {
            *r = new.take().unwrap_or(*r);
        }
    }

    /// Moves every register to where the next block expects it.
    fn home(&mut self) {
        while let Some(r) = (0..8).find(|&r| self.regs[r] != HOME[r]) {
            // One whose place is free, or else out of the way, to break a circle.
            match (0..8).find(|&r| self.regs[r] != HOME[r] && !self.regs.contains(&HOME[r])) {
                Some(r) => {
                    self.fp1(FMOV, HOME[r], self.regs[r]);
                    self.regs[r] = HOME[r];
                }
                None => {
                    self.fp1(FMOV, 0, self.regs[r]);
                    self.regs[r] = 0;
                }
            }
        }
    }

    fn save_regs(&mut self) {
        for (i, r) in self.regs.into_iter().enumerate() {
            self.str(r, CORE, offset_of!(Core, regs) + 8 * i);
        }
    }

    fn save_state(&mut self) {
        self.save_regs();
        self.str_w(FLAGS, offset_of!(Core, flags));
    }

    fn load_state(&mut self) {
        for (i, r) in self.regs.into_iter().enumerate() {
            self.ldr(r, CORE, offset_of!(Core, regs) + 8 * i);
        }
        self.ldr_w(FLAGS, offset_of!(Core, flags));
        self.load_fixed();
    }

    /// What calls into Rust lose.
    fn load_fixed(&mut self) {
        self.constant(24, 512.0);
        for h in 4..8 {
            self.ldr_w(BASES + h - 4, offset_of!(Core, bases) + 4 * h as usize);
        }
        self.put(0x0b00_0000 | TIME << 16 | (BASES + 1) << 5 | (BASES + 1));
    }

    /// Address register `h` was set to w8.
    fn based(&mut self, h: u8) {
        let to = BASES + h as u32 - 4;
        // add w14, w8, w28 or mov
        self.put(if h == 5 { 0x0b00_0000 | TIME << 16 | 8 << 5 | to } else { 0x2a00_03e0 | 8 << 16 | to });
    }

    /// Has the last instruction, which left a value in d0, leave it in `d`.
    fn redirect(&mut self, d: u32) {
        let last = self.code.last_mut().unwrap();
        debug_assert!(*last & 31 == 0);
        *last |= d;
    }

    /// Has the interpreter do an instruction, and puts the registers where they should be after it.
    fn interpret(&mut self, insn: &Insn, pc: usize, after: [u32; 8]) {
        self.save_state();
        self.mov(2, insn as *const Insn as u64);
        self.mov(3, pc as u64);
        self.call(step as *const () as usize);
        self.put(0x2a00_03e0 | EXIT); // mov w29, w0
        self.regs = after;
        self.load_state();
    }

    /// A term's value: the register holding it, using `scratch` if it isn't simply one.
    fn term(&mut self, t: &Term, scratch: u32) -> u32 {
        let r = self.r(t.reg);
        if t.sign == 0.0 {
            self.constant(scratch, t.imm);
        } else if t.sign == 1.0 {
            return r;
        } else if t.sign == -1.0 {
            self.fp1(0x1e61_4000, scratch, r);
        } else {
            self.constant(scratch, t.sign);
            self.fp2(FMUL, scratch, scratch, r);
        }
        scratch
    }

    /// `d0 += x·y`, or `d0 = x·y` for the first of a sum.
    fn product(&mut self, x: &Term, y: &Term, first: bool) {
        if *x == Term::default() || *y == Term::default() {
            return if first { self.put(0x9e67_03e0) } else { () };
        }
        let one = |t: &Term| t.sign == 0.0 && t.imm == 1.0;
        let (into, x) = (if first { 0 } else { 1 }, self.term(x, 2));
        let value = if one(y) {
            x
        } else {
            let y = self.term(y, 3);
            self.fp2(FMUL, into, x, y);
            into
        };
        if !first {
            self.fp2(FADD, 0, 0, value);
        } else if value != 0 {
            self.fp1(FMOV, 0, value);
        }
    }

    fn plus(&mut self, t: &Term) {
        if *t != Term::default() {
            let r = self.term(t, 2);
            self.fp2(FADD, 0, 0, r);
        }
    }

    /// Rounds d0 into `d`.
    fn round(&mut self, d: u32) {
        if self.live {
            return self.redirect(d);
        }
        self.put(0x9e66_0000 | 8); // fmov x8, d0
        self.put(0xd374_f909); // ubfx x9, x8, #52, #11
        self.put(0xf860_7800 | 9 << 16 | 24 << 5 | 9); // ldr x9, [x24, x9, lsl #3]
        self.put(0x8a00_0000 | 9 << 16 | 8 << 5 | 8);
        self.put(0x9e67_0000 | 8 << 5 | d);
    }
}

const FMUL: u32 = 0x1e60_0800;
const FADD: u32 = 0x1e60_2800;
const FSUB: u32 = 0x1e60_3800;
const FMAXNM: u32 = 0x1e60_6800;
const FMINNM: u32 = 0x1e60_7800;
const FLOOR: u32 = 0x1e65_4000;
const FMOV: u32 = 0x1e60_4000;
const FABS: u32 = 0x1e60_c000;

/// The simple forms of unit B.
#[derive(Clone, Copy, PartialEq)]
enum Simple {
    /// `|x| + y` and `y - |x|`.
    AbsAdd,
    AbsSub,
    /// Lesser and greater of ±x and y.
    Min(f64),
    Max(f64),
    AbsX,
    AbsY,
    Copy,
    /// Writes nothing.
    Nothing,
    /// Writes nothing, but its flags are those of `d + y`.
    Test,
    /// `d ± y`, `±y` held to ±1, `|y|`, `-y`.
    Add,
    Clip,
    Negate,
    /// A phase wrapped to ±1, the triangle of one, and one scaled to 0 to 1.
    Wrap,
    Triangle,
    Sign,
    /// x times a power of two, wrapped to ±512.
    Shift(i32),
    /// `d` plus an address register.
    AddAddress(u8),
    /// Bits of x and y as fractions of 2^-23: and, or, exclusive or, with x or the result inverted.
    Bits(u16),
    /// Splits y into a power from a table and what is left; writes two registers.
    Exp,
    /// The start of a section; see `Core::begin`.
    Begin,
    /// Anything else, which the interpreter works out.
    Other,
}

/// Units that keep nothing in their destination register.
fn writes(k: Simple) -> bool {
    !matches!(k, Simple::Nothing | Simple::Test | Simple::Exp | Simple::Begin | Simple::Other)
}

fn simple(w: u16) -> Simple {
    let (high, b) = (w >> 15 == 1, w >> 8 & 15);
    match (high, b) {
        (true, 0xf) if w == 0xff71 => Simple::Begin,
        (true, 0xf) => match (w >> 6 & 3, w >> 4 & 3, w & 8 != 0) {
            (0, 2, true) => Simple::Sign,
            (1, 0, _) => Simple::Copy,
            (1, 3, _) | (2 | 3, ..) => Simple::Nothing,
            (1, 2, true) if w & 4 != 0 => Simple::AddAddress((w & 7) as u8),
            (0, 1, true) => Simple::Exp,
            _ => Simple::Other,
        },
        (true, 0xe) => match (w >> 6 & 3, w >> 4 & 3, w & 8 != 0) {
            (0, ..) => Simple::Test,
            (1, ..) => Simple::Copy,
            (2, ..) => Simple::Other,
            (_, 0, _) => Simple::Add,
            (_, 1, true) => Simple::Clip,
            (_, 1, false) => Simple::AbsY,
            (_, 2, true) => Simple::Triangle,
            (_, 2, false) => Simple::Wrap,
            (_, _, true) => Simple::Negate,
            _ => Simple::Other,
        },
        (true, 0xc | 0xd) => {
            let y = (w & 15) as i32;
            Simple::Shift(match w >> 4 & 3 {
                0 => return Simple::Other,
                1 => y,
                2 => -y,
                _ => -16 - y,
            })
        }
        (false, 0xc | 0xd) => Simple::AbsAdd,
        (false, 0xe | 0xf) => Simple::AbsSub,
        (false, _) => Simple::Bits(b >> 1),
        (true, 0 | 1) => Simple::Min(1.0),
        (true, 2 | 3) => Simple::Min(-1.0),
        (true, 4 | 5) => Simple::Max(1.0),
        (true, 6 | 7) => Simple::Max(-1.0),
        (true, 8 | 9) => Simple::AbsX,
        (true, _) => Simple::AbsY,
    }
}

/// The registers that `Simple::Other` may write, as bits.
fn others(w: u16) -> u32 {
    let bit = |r: u16| 1 << (r & 7);
    let (d, y) = (w >> 12, w);
    bit(d) | match (w >> 8 & 15, w >> 6 & 3, w >> 4 & 3, w & 8 != 0) {
        (0xe, 2, ..) => bit(d + 1) | bit(y),
        (0xc | 0xd, _, _, false) => bit(y),
        (0xf, 0, 0, _) => bit(d + 1) | bit(y),
        (0xf, 0, 1, _) => bit(d + 1) | bit(d + 3) | bit(y),
        (0xf, 0, 2, _) => bit(y),
        _ => 0,
    }
}

fn operands(w: u16, imm: f64) -> (Term, Term) {
    let reg = |f: u16, sign: f64| Term { imm: 0.0, sign, reg: f as u8 & 7 };
    let b = (w >> 15) << 4 | w >> 8 & 15;
    // These two groups spend the mode and sign bits on what to do.
    let register = b == 0x1f || b == 0x1e && w >> 6 & 3 == 3;
    let add = w >> 6 & 3 == 3 && w >> 4 & 3 == 0 && b == 0x1e;
    let y = if w >> 4 & 3 != 0 && !register {
        Term { imm, sign: 0.0, reg: 0 }
    } else {
        reg(w, if w & 8 != 0 && (!register || add) { -1.0 } else { 1.0 })
    };
    (reg(w >> 6, 1.0), y)
}

/// The registers a unit writes, as bits.
fn writes_to(op: &Op) -> u32 {
    match *op {
        Op::Sum(ref s) => 1 << s.d,
        Op::Product { d, .. } | Op::Products { d, .. } => 1 << d,
        Op::Newton { w } if w >> 4 & 3 != 0 => 1 << (w >> 12 & 7),
        Op::Newton { w } => 1 << (w >> 12 & 7) | 1 << ((w >> 12) + 1 & 7) | 1 << (w & 7),
        Op::B { w, .. } => match simple(w) {
            Simple::Exp => 1 << (w >> 12 & 7) | 1 << (w & 7),
            Simple::Other => others(w),
            k if writes(k) => 1 << (w >> 12 & 7),
            _ => 0,
        },
        Op::Mem { reg, .. } | Op::Section { reg, .. } | Op::Mailbox { reg, .. } | Op::Ring { reg, .. } | Op::Table { reg, .. } if reg < 8 => 1 << reg,
        _ => 0,
    }
}

/// Whether the code below covers all of an instruction.
fn covered(insn: &Insn) -> bool {
    let others = |i: usize| insn.ops.iter().enumerate().filter(|(j, _)| *j != i).fold(0, |m, (_, o)| m | writes_to(&o.0));
    insn.ops.iter().enumerate().all(|(i, (op, _))| match *op {
        Op::Unknown { .. } => false,
        // These write several registers, so nothing else may want the same ones.
        Op::Newton { .. } => always(insn, i) && others(i) & writes_to(op) == 0,
        Op::B { w, .. } => match simple(w) {
            Simple::Exp => w >> 12 & 7 != w & 7 && always(insn, i) && others(i) & writes_to(op) == 0,
            Simple::Other => always(insn, i) && others(i) & writes_to(op) == 0,
            // A sum out of range does the instruction over.
            Simple::Begin => always(insn, i) && !insn.ops.iter().any(|o| matches!(o.0, Op::Sum(_) | Op::Product { .. } | Op::Products { .. })),
            _ => true,
        },
        Op::Flags { group: 1.., unit } => insn.ops.iter().all(|o| o.1 != unit) || late(insn, unit) || early(insn, i),
        _ => true,
    })
}

/// Whether a unit runs whatever the flags.
fn always(insn: &Insn, i: usize) -> bool {
    insn.conds.iter().all(|c| (c.skip[0] | c.skip[1]) >> i & 1 == 0)
}

/// Whether `flags` can tell a unit's flags from its result.
fn tells(op: &Op) -> bool {
    match *op {
        Op::Sum(_) | Op::Product { .. } | Op::Products { .. } => true,
        Op::B { w, .. } => !matches!(simple(w), Simple::Nothing | Simple::Exp | Simple::Begin | Simple::Other),
        _ => false,
    }
}

/// Whether a unit always runs and its result is still there after the others.
fn late(insn: &Insn, unit: u8) -> bool {
    let Some(j) = insn.ops.iter().position(|o| o.1 == unit) else { return false };
    let others = insn.ops.iter().enumerate().filter(|(i, _)| *i != j).fold(0, |m, (_, o)| m | writes_to(&o.0));
    tells(&insn.ops[j].0) && always(insn, j) && others & writes_to(&insn.ops[j].0) == 0
}

/// Whether the flags that operation `i` takes can be worked out right after the unit they are of. That
/// changes nothing if the operation always runs and nothing else that may run sets the same ones.
fn early(insn: &Insn, i: usize) -> bool {
    let Op::Flags { group, unit } = insn.ops[i].0 else { return false };
    let Some(j) = insn.ops.iter().position(|o| o.1 == unit) else { return false };
    let apart = |a: usize, b: usize| insn.conds.iter().any(|c| {
        let skips = |n: usize, at: usize| c.skip[n] >> at & 1 == 1;
        skips(0, a) && skips(1, b) || skips(1, a) && skips(0, b)
    });
    j < i && always(insn, i) && tells(&insn.ops[j].0) && insn.ops.iter().enumerate().all(|(k, o)| match o.0 {
        Op::Flags { group: g, unit: u } if k != i && g == group => insn.ops.iter().position(|o| o.1 == u).is_none_or(|u| apart(j, u)),
        _ => true,
    })
}

/// The way in: saves what the caller needs back, loads the DSP's registers and jumps to x7.
fn enter() -> Vec<u32> {
    let mut a = Asm { regs: HOME, ..Asm::default() };
    // stp x29, x30, x27 to x19 and d15 to d8 on the stack.
    a.put(0xa9b5_7bfd);
    for (i, r) in [19u32, 21, 23, 25, 27].into_iter().enumerate() {
        a.put(0xa900_0000 | (2 + 2 * i as u32) << 15 | (r + 1) << 10 | SP << 5 | r);
    }
    for (i, r) in [8u32, 10, 12, 14].into_iter().enumerate() {
        a.put(0x6d00_0000 | (12 + 2 * i as u32) << 15 | (r + 1) << 10 | SP << 5 | r);
    }
    for (to, from) in [(CORE, 0), (SHARED, 1), (20, 2), (21, 3), (22, 4), (23, 5), (26, 6)] {
        a.put(0xaa00_03e0 | from << 16 | to);
    }
    a.mov(24, KEEP.as_ptr() as u64);
    a.ldr_w(TIME, offset_of!(Core, t));
    a.put(0x4b00_03e0 | TIME << 16 | TIME); // neg
    a.put(0xaa00_03e0 | 7 << 16 | 9);
    a.load_state();
    a.put(0xd61f_0000 | 9 << 5);
    a.finish()
}

/// The way out, with the answer in w29.
fn leave() -> Vec<u32> {
    let mut a = Asm { regs: HOME, ..Asm::default() };
    a.save_state();
    a.put(0x2a00_03e0 | EXIT << 16);
    for (i, r) in [8u32, 10, 12, 14].into_iter().enumerate() {
        a.put(0x6d40_0000 | (12 + 2 * i as u32) << 15 | (r + 1) << 10 | SP << 5 | r);
    }
    for (i, r) in [19u32, 21, 23, 25, 27].into_iter().enumerate() {
        a.put(0xa940_0000 | (2 + 2 * i as u32) << 15 | (r + 1) << 10 | SP << 5 | r);
    }
    a.put(0xa8cb_7bfd);
    a.put(0xd65f_03c0);
    a.finish()
}

fn translate(pc: usize, end: usize, insns: &[Box<Insn>], live: bool, dsp: usize) -> Vec<u32> {
    let mut a = Asm { live, dsp, regs: HOME, ..Asm::default() };
    let next = end as u64 & 0x7fff;
    a.mov(EXIT, next);

    // Flags reach the condition words one instruction late; what came before the block isn't known.
    let mut pending = true;
    let mut cold = vec![];
    let mut at = pc;
    for (n, insn) in insns.iter().enumerate() {
        let sets = insn.ops.iter().any(|o| matches!(o.0, Op::Flags { group: 1.., .. }));
        if covered(insn) {
            let before = a.regs;
            let out_of_range = one(&mut a, insn);
            if pending {
                a.ldr_w(8, offset_of!(Core, pending.0));
                a.ldr_w(9, offset_of!(Core, pending.1));
                a.put(0x0a20_0000 | 8 << 16 | FLAGS << 5 | FLAGS); // bic
                a.put(0x2a00_0000 | 9 << 16 | FLAGS << 5 | FLAGS); // orr
            }
            if sets {
                a.str_w(6, offset_of!(Core, pending.0));
                a.str_w(7, offset_of!(Core, pending.1));
            } else if pending {
                a.str_w(31, offset_of!(Core, pending.0));
                a.str_w(31, offset_of!(Core, pending.1));
            }
            if !out_of_range.is_empty() {
                cold.push((out_of_range, a.here(), n, at, before, a.regs));
            }
        } else {
            a.interpret(insn, at, a.regs);
            if n + 1 < insns.len() {
                a.mov(EXIT, next);
            }
        }
        pending = sets;
        at += insn.len as usize;
    }
    a.home();
    a.follow(insns.last().unwrap(), insns.len() as u32, next);
    for (branches, back, n, at, before, after) in cold {
        a.land(branches);
        a.regs = before;
        a.interpret(&insns[n], at, after);
        if n + 1 < insns.len() {
            a.mov(EXIT, next);
        }
        let j = a.jump();
        a.aim(j, back);
    }
    a.finish()
}

/// One instruction, up to its registers' new values. Returns the branches a sum out of range takes,
/// all before anything but new values and scratch registers has changed.
fn one(a: &mut Asm, insn: &Insn) -> Vec<usize> {
    let mut out_of_range = vec![];
    let sets = insn.ops.iter().any(|o| matches!(o.0, Op::Flags { group: 1.., .. }));
    if sets {
        a.mov(6, 0);
        a.mov(7, 0);
    }
    for (i, (op, _)) in insn.ops.iter().enumerate() {
        let mut skips = vec![];
        let tests: Vec<(u32, bool)> = insn
            .conds
            .iter()
            .flat_map(|c| [(0, c.flag, !c.not), (1, c.flag, c.not)].into_iter().filter(|t| c.skip[t.0] >> i & 1 == 1))
            .map(|(_, flag, set)| (flag as u32 & 31, set))
            .collect();
        let target = |a: &mut Asm, d: u8| {
            let first = a.new[d as usize & 7].is_none();
            let to = a.target(d);
            if first && !tests.is_empty() {
                a.fp1(FMOV, to, a.r(d));
            }
            to
        };
        // Where the value goes, filled with the old one in case the unit is skipped.
        let to = match *op {
            Op::Sum(ref s) => target(a, s.d),
            Op::Product { d, .. } | Op::Products { d, .. } => target(a, d),
            Op::B { w, .. } if writes(simple(w)) => target(a, (w >> 12) as u8),
            Op::Mem { reg, .. } | Op::Section { reg, .. } | Op::Mailbox { reg, .. } | Op::Ring { reg, .. } | Op::Table { reg, .. }
                if reg < 8 =>
            {
                target(a, reg)
            }
            _ => 0,
        };
        for &(flag, set) in &tests {
            skips.push(a.on_bit(FLAGS, flag, set));
        }
        let mut sum = |a: &mut Asm| {
            // Without rounding the value can go straight to its place.
            if a.live {
                a.round(to);
            }
            a.fp1(FABS, 1, if a.live { to } else { 0 });
            a.fp2(0x1e60_2000, 0, 1, 24);
            out_of_range.push(a.on(GE));
            if !a.live {
                a.round(to);
            }
        };
        match *op {
            Op::Sum(ref s) => {
                let Sum { p, q, r, s, t, u, h, .. } = &**s;
                a.product(p, q, true);
                a.product(r, s, false);
                a.plus(t);
                a.plus(u);
                if *h != 0 {
                    a.ldr(2, CORE, offset_of!(Core, h) + 8 * *h as usize);
                    a.fp2(FADD, 0, 0, 2);
                }
                sum(a);
            }
            Op::Product { p, ref q, ref t, .. } => {
                a.product(&Term { imm: 0.0, sign: 1.0, reg: p }, q, true);
                a.plus(t);
                sum(a);
            }
            Op::Products { p, r, ref q, ref s, .. } => {
                a.product(&Term { imm: 0.0, sign: 1.0, reg: p }, q, true);
                a.product(&Term { imm: 0.0, sign: 1.0, reg: r }, s, false);
                sum(a);
            }
            Op::B { w, y: y_value } => {
                let (x, y) = operands(w, y_value);
                let kind = simple(w);
                let xr = a.r(x.reg);
                let dr = a.r((w >> 12) as u8);
                let yr = if writes(kind) { a.term(&y, 2) } else { 0 };
                let wrap = |a: &mut Asm, m: f64| a.modulo(m);
                let add = |a: &mut Asm, k: f64| {
                    a.constant(5, k);
                    a.fp2(FADD, 0, 0, 5);
                };
                match kind {
                    Simple::AbsAdd | Simple::AbsSub => {
                        a.fp1(FABS, 1, xr);
                        if kind == Simple::AbsAdd { a.fp2(FADD, 0, 1, yr) } else { a.fp2(FSUB, 0, yr, 1) }
                    }
                    Simple::Min(k) | Simple::Max(k) => {
                        let xr = a.term(&Term { sign: k, ..x }, 1);
                        a.fp2(if matches!(kind, Simple::Min(_)) { FMINNM } else { FMAXNM }, 0, xr, yr);
                    }
                    Simple::AbsX => a.fp1(FABS, 0, xr),
                    Simple::AbsY => a.fp1(FABS, 0, yr),
                    Simple::Copy => a.fp1(FMOV, 0, yr),
                    Simple::Nothing | Simple::Test => {}
                    Simple::AddAddress(h) => {
                        a.ldr(3, CORE, offset_of!(Core, h) + 8 * h as usize);
                        a.fp2(FADD, 0, dr, 3);
                        wrap(a, 512.0);
                    }
                    Simple::Bits(k) => {
                        a.constant(3, 8_388_608.0);
                        a.fp2(FMUL, 4, xr, 3);
                        a.put(0x9e60_0000 | 4 << 5 | 8); // fcvtns x8, d4
                        a.fp2(FMUL, 4, yr, 3);
                        a.put(0x9e60_0000 | 4 << 5 | 9);
                        a.put(match k {
                            0 => 0x8a08_0000,
                            1 => 0x8a28_0000, // bic: y and not x
                            2 => 0xaa08_0000,
                            3 => 0xaa28_0000, // orn
                            4 => 0xca08_0000,
                            _ => 0xca28_0000, // eon
                        } | 9 << 5 | 8);
                        a.put(0x9e62_0000 | 8 << 5); // scvtf d0, x8
                        a.constant(3, 1.0 / 8_388_608.0);
                        a.fp2(FMUL, 0, 0, 3);
                        wrap(a, 512.0);
                    }
                    Simple::Exp => {
                        let y = a.r(w as u8);
                        let (d, rest) = (a.target((w >> 12) as u8), a.target(w as u8));
                        a.fp1(FLOOR, 0, y);
                        a.put(0x9e78_0000 | 8); // fcvtzs x8, d0
                        a.put(0xb100_5108); // adds x8, x8, #20
                        a.put(0x9a9f_5108); // csel x8, x8, xzr, pl
                        a.mov(9, 27);
                        a.put(0xeb09_011f); // cmp x8, x9
                        a.put(0x9a89_d108); // csel x8, x8, x9, le
                        a.mov(9, super::exec::exp_table() as u64);
                        a.put(0xfc60_7800 | 8 << 16 | 9 << 5 | d);
                        a.fp2(FSUB, 0, y, 0);
                        a.round(rest);
                    }
                    Simple::Begin => begin(a),
                    Simple::Other => {
                        a.save_regs();
                        outside(a, outcome as *const () as usize, |a| {
                            a.mov(2, w as u64);
                            a.constant(0, y_value);
                        });
                        for r in (0..8).filter(|r| others(w) >> r & 1 == 1) {
                            let to = a.target(r);
                            a.ldr(to, CORE, offset_of!(Core, out) + 8 * r as usize);
                        }
                    }
                    Simple::Add => a.fp2(FADD, 0, dr, yr),
                    Simple::Clip => {
                        a.constant(3, 1.0);
                        a.fp2(FMINNM, 0, yr, 3);
                        a.constant(3, -1.0);
                        a.fp2(FMAXNM, 0, 0, 3);
                    }
                    Simple::Negate => a.fp1(0x1e61_4000, 0, yr),
                    Simple::Wrap => {
                        a.fp1(FMOV, 0, yr);
                        add(a, 1.0);
                        wrap(a, 2.0);
                        add(a, -1.0);
                    }
                    Simple::Triangle => {
                        a.fp1(0x1e61_4000, 0, yr);
                        add(a, -1.5);
                        add(a, 1.0);
                        wrap(a, 2.0);
                        add(a, -1.0);
                        a.fp1(FABS, 0, 0);
                        a.constant(3, -2.0);
                        a.fp2(FMUL, 0, 0, 3);
                        add(a, 1.0);
                    }
                    Simple::Sign => {
                        a.constant(3, 1.0);
                        a.constant(4, -1.0);
                        a.put(0x1e60_2008 | yr << 5); // fcmp y, #0
                        a.put(0x1e60_0c00 | 3 << 16 | MI << 12 | 4 << 5 | 3); // fcsel d3, d4, d3, mi
                        a.put(0x9e67_03e0); // fmov d0, xzr
                        a.put(0x1e60_0c00 | 3 << 16 | EQ << 12); // fcsel d0, d0, d3, eq
                    }
                    Simple::Shift(sh) => {
                        a.constant(3, 2f64.powi(sh + 32));
                        a.fp2(FMUL, 0, xr, 3);
                        a.fp1(FLOOR, 0, 0);
                        a.constant(3, 2f64.powi(-32));
                        a.fp2(FMUL, 0, 0, 3);
                        add(a, 512.0);
                        wrap(a, 1024.0);
                        add(a, -512.0);
                    }
                }
                if writes(kind) {
                    a.round(to);
                }
            }
            Op::Idle | Op::Halt | Op::Return | Op::Jump { .. } => {
                let (code, test) = match *op {
                    Op::Jump { to, call, flag, not } => ((if call { CALL } else { GO }) << 16 | to as u32, Some((flag, not))),
                    Op::Return => (RETURN << 16, None),
                    Op::Halt => (HALT << 16, None),
                    _ => (0, None),
                };
                if *op != Op::Idle {
                    if let Some((flag, not)) = test {
                        skips.push(a.on_bit(FLAGS, flag as u32 & 31, not));
                    }
                    a.mov(EXIT, code as u64);
                }
            }
            Op::Address { h, reg: 8.., value } => {
                a.constant(0, value);
                a.str(0, CORE, offset_of!(Core, h) + 8 * h as usize);
                a.mov(8, super::exec::base_of(value) as u32 as u64);
                a.str_w(8, offset_of!(Core, bases) + 4 * h as usize);
                a.based(h);
            }
            Op::Address { h, reg, .. } if a.live => {
                a.fp1(FMOV, 0, a.r(reg));
                a.modulo(512.0);
                a.str(0, CORE, offset_of!(Core, h) + 8 * h as usize);
                a.put(0x9e58_c800 | 8); // fcvtzs x8, d0, #14
                a.str_w(8, offset_of!(Core, bases) + 4 * h as usize);
                a.based(h);
            }
            Op::Address { h, reg, .. } => outside(a, address as *const () as usize, |a| {
                a.mov(2, h as u64);
                a.fp1(FMOV, 0, a.r(reg));
            }),
            Op::Tap { reg, large, to } => outside(a, tap as *const () as usize, |a| {
                a.mov(2, large as u64);
                a.mov(3, to as u64);
                a.fp1(FMOV, 0, a.r(reg));
            }),
            Op::Mem { reg, at } => transfer(a, to, reg, at >> 13, 0, at & 0x1fff),
            Op::Section { reg, at } if at >> 13 < 2 => transfer(a, to, reg, at >> 13, 5, at & 0x3ff),
            Op::Section { reg, at } => transfer(a, to, reg, at >> 13, 4, at & 0x1fff),
            Op::Mailbox { reg, h, at } => transfer(a, to, reg, 1, h, at),
            Op::Ring { reg, at } => transfer(a, to, reg, 0, 6, at),
            Op::Table { reg, h, at } => transfer(a, to, reg, 8, h, at),
            Op::Flags { group: 0, .. } => {}
            Op::Flags { group, unit } => {
                // A unit that isn't there leaves the flags alone.
                if let Some((from, _)) = insn.ops.iter().find(|o| o.1 == unit)
                    && late(insn, unit)
                {
                    flags(a, from, group as u32);
                }
            }
            Op::Newton { w } => {
                let (d, e, y) = ((w >> 12) as u8, (w >> 12) as u8 + 1, w as u8);
                let old = [d, e, y].map(|r| a.r(r));
                let to = a.target(d);
                if w >> 4 & 3 != 0 {
                    a.constant(0, 0.25);
                    a.fp2(FMUL, 0, 0, old[2]);
                    a.fp2(FMUL, 0, 0, old[2]);
                    a.round(to);
                } else {
                    // The same order as the interpreter, where a later write wins.
                    a.fp2(FMUL, 0, old[0], old[1]);
                    a.round(to);
                    a.fp2(FMUL, 4, old[1], old[2]);
                    a.constant(0, 2.0);
                    a.fp2(FSUB, 0, 0, 4);
                    let to = a.target(e);
                    a.round(to);
                    a.fp1(FMOV, 0, 4);
                    let to = a.target(y);
                    a.round(to);
                }
            }
            Op::Unknown { .. } => unreachable!("covered() lets none through"),
        }
        // Flags of a unit that may be skipped, or whose result won't last.
        for (k, (of, _)) in insn.ops.iter().enumerate() {
            if let Op::Flags { group: group @ 1.., unit } = *of
                && insn.ops.iter().position(|o| o.1 == unit) == Some(i)
                && !late(insn, unit)
                && early(insn, k)
            {
                flags(a, op, group as u32);
            }
        }
        a.land(skips);
    }
    a.commit();
    out_of_range
}

/// Adds four flags of a unit's result to the ones taking effect after the next instruction.
fn flags(a: &mut Asm, from: &Op, group: u32) {
    let (d, forced) = match *from {
        Op::Sum(ref s) => (s.d, None),
        Op::Product { d, .. } | Op::Products { d, .. } => (d, None),
        Op::B { w, y } => {
            let k = simple(w);
            if k == Simple::Test {
                let y = a.term(&operands(w, y).1, 2);
                a.fp2(FADD, 25, a.r((w >> 12) as u8), y);
            }
            let forced = match k {
                Simple::Min(k) | Simple::Max(k) => Some((k, operands(w, y))),
                _ => None,
            };
            (if k == Simple::Test { 8 } else { (w >> 12) as u8 & 7 }, forced)
        }
        _ => unreachable!(),
    };
    let v = if d == 8 { 25 } else { a.new[d as usize].unwrap() };
    let cset = |a: &mut Asm, w: u32, c: u32| a.put(0x1a9f_07e0 | (c ^ 1) << 12 | w);
    let or = |a: &mut Asm, w: u32, by: u32| a.put(0x2a00_0000 | w << 16 | by << 10 | 8 << 5 | 8);
    a.put(0x1e60_2008 | v << 5); // fcmp v, #0
    cset(a, 8, NE);
    cset(a, 9, PL);
    cset(a, 10, LS);
    if let Some((k, (x, y))) = forced {
        // For the lesser and greater, "zero" says the two were equal.
        cset(a, 10, MI);
        let (x, y) = (a.term(&Term { sign: k, ..x }, 1), a.term(&y, 2));
        a.fp2(0x1e60_2000, 0, x, y);
        cset(a, 8, NE);
        cset(a, 11, EQ);
        a.put(0x2a00_0000 | 11 << 16 | 10 << 5 | 10);
    }
    or(a, 9, 1);
    or(a, 10, 3);
    a.fp1(FABS, 1, v);
    a.fp2(0x1e60_2000, 0, 1, 24);
    cset(a, 9, MI);
    or(a, 9, 2);
    let sh = 4 * group;
    a.mov(9, 0xf << sh);
    a.put(0x2a00_0000 | 9 << 16 | 6 << 5 | 6);
    a.put(0x0a20_0000 | 9 << 16 | 7 << 5 | 7);
    a.put(0x2a00_0000 | 8 << 16 | sh << 10 | 7 << 5 | 7);
}

/// The first instruction of a section: clears its signals if it didn't run last sample.
fn begin(a: &mut Asm) {
    let due = offset_of!(Core, due) as u32;
    assert!(due < 4096);
    a.put(0x4b00_0000 | TIME << 16 | (BASES + 1) << 5 | 8); // sub w8, w14, w28
    a.put(0x5300_0000 | 8 << 16 | 10 << 10 | 8 << 5 | 8); // ubfx w8, w8, #8, #3
    a.put(0x9100_0000 | due << 10 | CORE << 5 | 10);
    a.put(0xf940_0000 | (offset_of!(Core, t) as u32 / 8) << 10 | CORE << 5 | 9);
    a.put(0xf860_7800 | 8 << 16 | 10 << 5 | 11); // ldr x11, [x10, x8, lsl #3]
    a.put(0x9100_0400 | 9 << 5 | 12); // add x12, x9, #1
    a.put(0xf820_7800 | 8 << 16 | 10 << 5 | 12); // str x12, [x10, x8, lsl #3]
    a.put(0xeb00_001f | 9 << 16 | 11 << 5); // cmp x11, x9
    let on_time = a.on(EQ);
    outside(a, silence as *const () as usize, |_| {});
    a.land(vec![on_time]);
}

/// Calls into Rust from the middle of an instruction, keeping what it has worked out so far.
fn outside(a: &mut Asm, f: usize, arguments: impl FnOnce(&mut Asm)) {
    // A called function keeps d8 to d15 only.
    let lost: Vec<u32> = a.regs.into_iter().chain(a.new.into_iter().flatten()).filter(|&d| d >= 16).collect();
    let slot = |d: u32| offset_of!(Core, spare) + 8 * (d as usize - 16);
    for &d in &lost {
        a.str(d, CORE, slot(d));
    }
    a.str_w(6, offset_of!(Core, spare_flags));
    a.str_w(7, offset_of!(Core, spare_flags) + 4);
    arguments(a);
    a.call(f);
    for &d in &lost {
        a.ldr(d, CORE, slot(d));
    }
    a.ldr_w(6, offset_of!(Core, spare_flags));
    a.ldr_w(7, offset_of!(Core, spare_flags) + 4);
    a.load_fixed();
}

/// Moves a word between register `reg` (8 and up store) and a bank, at `at` plus address register
/// `h`, or absolute if that is 0. Bank 8 is bank 5 with only 11 address bits. `to` is where a loaded
/// value goes.
fn transfer(a: &mut Asm, to: u32, reg: u8, bank: u16, h: u8, at: u16) {
    let loads = reg < 8;
    let d = if loads { to } else { a.r(reg) };
    let mem = |a: &mut Asm, x: u32| {
        // ldr or str d, [x, x8, lsl #3]
        a.put(if loads { 0xfc60_7800 } else { 0xfc20_7800 } | d | 8 << 16 | x << 5);
    };
    if a.live && bank == 4 && !loads && h == 0 {
        if let Some((back, word)) = super::live::address(a.dsp, at as usize) {
            let slot = (offset_of!(Core, sent) as u32 / 8 + back as u32) << 10 | CORE << 5 | 9;
            a.put(0xf940_0000 | slot);
            a.mov(8, word);
            a.put(0xf900_0000 | 9 << 5 | 8);
            a.str(d, 9, 8);
            a.put(0x9100_4000 | 9 << 5 | 9); // add x9, x9, #16
            a.put(0xf900_0000 | slot);
        }
        return;
    }
    let pointer = |a: &mut Asm, at: usize| a.put(0xf940_0000 | (at as u32 / 8) << 10 | CORE << 5 | 9);
    let window = offset_of!(Core, window);
    if h == 0 {
        // A word that never moves.
        let (bits, x) = match bank {
            2 => (13, offset_of!(Core, page)),
            3 => (13, offset_of!(Core, io)),
            4 if loads => (11, 0),
            5 | 8 if at & 0x400 == 0 => (10, 0),
            5 | 8 if a.live => (10, window),
            6 => (13, 0),
            _ => (0, 0),
        };
        let at = at as usize & ((1 << bits) - 1);
        if bits != 0 && at < 4096 {
            let x = match bank {
                _ if x != 0 => {
                    pointer(a, x);
                    9
                }
                4 => 26,
                6 => 23,
                _ => 22,
            };
            return if loads { a.ldr(d, x, 8 * at) } else { a.str(d, x, 8 * at) };
        }
    }
    let low = |bits: u32| 0x1200_0000 | (bits - 1) << 10 | 8 << 5 | 8; // and w8, w8, #mask
    let plus = |x: u32, y: u32| 0x0b00_0000 | y << 16 | x << 5 | 8; // add w8, wx, wy
    if bank < 2 && h == 0 {
        a.put(0x1100_0000 | (at as u32 & 0x7ff) << 10 | TIME << 5 | 8); // add w8, w28, #at
        a.put(low(11));
        return mem(a, 20 + bank as u32);
    }
    if h == 0 {
        a.mov(8, at as u64);
    } else {
        let base = BASES + h as u32 - 4;
        a.put(0x1100_0000 | (at as u32 & 0xfff) << 10 | base << 5 | 8);
        if at > 0xfff {
            a.put(0x1140_0000 | (at as u32 >> 12) << 10 | 8 << 5 | 8);
        }
        match (bank < 2, h == 5) {
            (true, false) => a.put(plus(8, TIME)),
            (false, true) => a.put(0x4b00_0000 | TIME << 16 | 8 << 5 | 8), // sub
            _ => {}
        }
    }
    let mut slow = vec![];
    match bank {
        0 | 1 => {
            a.put(low(11));
            return mem(a, 20 + bank as u32);
        }
        2 | 3 => {
            a.put(low(13));
            pointer(a, if bank == 2 { offset_of!(Core, page) } else { offset_of!(Core, io) });
            return mem(a, 9);
        }
        4 if loads => {
            a.put(low(11));
            return mem(a, 26);
        }
        5 | 8 if h != 0 => {
            slow.push(a.on_bit(8, 10, true));
            a.put(low(10));
            mem(a, 22);
            slow.push(a.jump());
            let (here, from) = (a.here(), slow.remove(0));
            a.aim(from, here);
            if a.live {
                a.put(low(10));
                pointer(a, window);
                mem(a, 9);
                return a.land(slow);
            }
        }
        6 => {
            a.put(low(13));
            return mem(a, 23);
        }
        _ => {}
    }
    outside(a, if loads { load as *const () as usize } else { store as *const () as usize }, |a| {
        a.put(0x2a00_03e0 | 8 << 16 | 3);
        a.mov(2, if bank == 8 { 5 } else { bank as u64 });
        if !loads {
            a.fp1(FMOV, 0, d);
        }
    });
    if loads {
        a.fp1(FMOV, d, 0);
    }
    a.land(slow);
}
