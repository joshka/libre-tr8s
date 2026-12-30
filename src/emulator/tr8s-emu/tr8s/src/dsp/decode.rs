//! Turns DSP program words into operations. Ported from roland-plugout-reveng's `dspdec.h`
//! (MIT, see LICENSE-roland-plugout-reveng), with the forms the TR-8S programs add.

use super::classes::{CORRECTED, INFERRED, MEASURED};

/// An operand that is either an immediate or left to the word's register field.
pub type Imm = f64;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// A sum of products, whatever word it came from, by which of its parts are there.
    Sum(Box<Sum>),
    /// Only `p·q + t`.
    Product { d: u8, p: u8, q: Term, t: Term },
    /// Only `p·q + r·s`, with registers for p and r.
    Products { d: u8, p: u8, r: u8, q: Term, s: Term },
    /// A unit that writes nothing but counts as having run.
    Idle,
    /// Unit A's Newton step.
    Newton { w: u16 },
    B { w: u16, y: Imm },
    /// Absolute halfword target; calls push the next address.
    Jump { to: u16, call: bool, flag: u8, not: bool },
    Return,
    Halt,
    /// Address register 4 to 7 from a register or, when `reg` is 8, a value.
    Address { h: u8, reg: u8, value: f64 },
    /// `reg` 0 to 7 loads, 8 to 15 stores register `reg - 8`.
    Mem { reg: u8, at: u16 },
    /// As `Mem`, relative to the running section's base registers.
    Section { reg: u8, at: u16 },
    /// Bank 1 at address register `h` plus `at`.
    Mailbox { reg: u8, h: u8, at: u16 },
    /// Bank 0 indexed by address register 6.
    Ring { reg: u8, at: u16 },
    /// Bank 5: indexed by address register `h`, or fixed when 0.
    Table { reg: u8, h: u8, at: u16 },
    Flags { group: u8, unit: u8 },
    /// Delay memory read at the address in a register, to three words from address register 5.
    Tap { reg: u8, large: bool, to: u16 },
    /// A transfer whose meaning isn't known.
    Unknown { w: u16 },
}

/// An operand: a constant plus a register times a sign, one of them zero.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Term {
    pub imm: f64,
    pub sign: f64,
    pub reg: u8,
}

/// `d = p·q + r·s + t + u`, which covers unit A and the multiplier without a branch.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Sum {
    pub d: u8,
    pub p: Term,
    pub q: Term,
    pub r: Term,
    pub s: Term,
    pub t: Term,
    pub u: Term,
    /// Address register to add, or 0.
    pub h: u8,
    /// Whether anything is written.
    pub writes: bool,
}

impl Sum {
    /// The cheapest operation that gives the same result.
    fn op(self) -> Op {
        let Sum { d, p, q, r, s, t, u, h, writes } = self;
        let plain = |t: Term| t.sign == 1.0 && t.imm == 0.0;
        if !writes {
            Op::Idle
        } else if h == 0 && plain(p) && r == ZERO && u == ZERO {
            Op::Product { d, p: p.reg, q, t }
        } else if h == 0 && p == ZERO && r == ZERO && plain(u) {
            Op::Product { d, p: u.reg, q: ONE, t }
        } else if h == 0 && p == ZERO && r == ZERO && u == ZERO {
            Op::Product { d, p: 0, q: ZERO, t }
        } else if h == 0 && plain(p) && (r.sign != 0.0 && r.imm == 0.0) && t == ZERO && u == ZERO {
            Op::Products { d, p: p.reg, r: r.reg, q, s: s.times(r.sign) }
        } else if h == 0 && plain(p) && r == ZERO && t == ZERO && plain(u) {
            Op::Products { d, p: p.reg, r: u.reg, q, s: ONE }
        } else {
            Op::Sum(Box::new(self))
        }
    }
}

const ZERO: Term = Term { imm: 0.0, sign: 0.0, reg: 0 };
const ONE: Term = Term { imm: 1.0, sign: 0.0, reg: 0 };

fn reg(reg: u16) -> Term {
    Term { imm: 0.0, sign: 1.0, reg: reg as u8 & 7 }
}

impl Term {
    fn times(self, k: f64) -> Term {
        Term { imm: self.imm * k, sign: self.sign * k, ..self }
    }
}

/// A register field whose bit 3 negates, or the immediate.
fn operand(mode: u16, field: u16, imm: f64) -> Term {
    match (mode & 3, field & 8) {
        (0, 0) => reg(field),
        (0, _) => reg(field).times(-1.0),
        _ => Term { imm, ..ZERO },
    }
}

fn unit_a(w: u16, imm: f64) -> Op {
    let (d, op, x, mode) = (w >> 12, w >> 9 & 7, w >> 6 & 7, w >> 4 & 3);
    let y = operand(mode, w & 15, imm);
    let base = Sum { d: d as u8 & 7, writes: true, ..Sum::default() };
    let old = reg(d);
    if d >= 8 {
        return Sum { p: reg(x), q: ONE, t: y, u: reg(op), ..base }.op();
    }
    let sum = match (op, x) {
        (0, 1) => Sum { t: y, ..base },
        (0, 2) => return Op::Newton { w },
        (0, 4 | 5) => Sum { t: y, u: old, h: x as u8, ..base },
        (0, 6 | 7) => Sum { t: y, u: old, ..base },
        (0, _) => Sum { writes: false, ..base },
        (1, _) => Sum { p: reg(x), q: ONE, t: y, u: old, ..base },
        (2, _) => Sum { p: reg(x), q: y, ..base },
        (3, _) => Sum { p: reg(x), q: y, u: old, ..base },
        (4, _) => Sum { p: reg(x), q: old, t: y, ..base },
        (5, _) => Sum { p: reg(x), q: old.times(-1.0), t: y, ..base },
        (6, _) => Sum { p: reg(x), q: ONE, t: y, ..base },
        _ => Sum { p: reg(x), q: ONE.times(-1.0), t: y, ..base },
    };
    sum.op()
}

fn multiply(w1: u16, w2: u16, iy: f64, ic: f64, iw: f64) -> Op {
    let (d, op1, x, ym) = (w1 >> 12, w1 >> 9 & 7, w1 >> 6 & 7, w1 >> 4 & 3);
    let (z, op2, c) = (w2 >> 12, w2 >> 9 & 7, w2 >> 6 & 7);
    let base = Sum { d: d as u8 & 7, ..Sum::default() };
    if op1 < 2 || d >= 8 && op1 < 4 {
        return base.op();
    }
    let mut q = if ym != 0 { Term { imm: iy, ..ZERO } } else { reg(w1) };
    let mut s = if op2 >> 1 != 0 { Term { imm: ic, ..ZERO } } else { reg(c) };
    if op2 == 0 && op1 >= 6 {
        // Bit 3 of a register Y keeps the first product. roland-plugout-reveng found no use for the
        // bit; here every multiply sets it, and a filter is unstable if it is ignored.
        if ym == 0 && w1 & 8 == 0 {
            q = ONE;
        }
        s = ONE;
    }
    let half = if d >= 8 { 0.5 } else { 1.0 };
    Sum {
        p: reg(x),
        q: q.times(if op1 & 1 != 0 { -half } else { half }),
        r: if op1 & 4 != 0 { operand(0, z, 0.0) } else { ZERO },
        s: s.times(half),
        t: if op1 & 2 != 0 { operand(w2 >> 4, w2 & 15, iw).times(half) } else { ZERO },
        writes: true,
        ..base
    }
    .op()
}

#[derive(Clone, Copy, Debug)]
pub struct Cond {
    pub flag: u8,
    pub not: bool,
    /// Operations to leave out when the condition holds, and when it doesn't.
    pub skip: [u32; 2],
}

#[derive(Clone, Debug, Default)]
pub struct Insn {
    pub ops: Vec<(Op, u8)>,
    pub conds: Vec<Cond>,
    pub len: u16,
    /// Halts the DSP: unknown class.
    pub bad: bool,
}

fn class(n: u16) -> Option<&'static str> {
    [MEASURED, CORRECTED, INFERRED].iter().find_map(|t| t.iter().find(|c| c.0 == n).map(|c| c.1))
}

struct Stream<'a> {
    words: &'a [u16],
    refs: u64,
}

impl Stream<'_> {
    /// `bits` bits from `byte`, left aligned, stepping over slots used as references.
    fn take(&self, byte: usize, bits: usize) -> u32 {
        let start = byte / 2;
        let mut pos = byte;
        let mut out = 0u32;
        let mut got = 0;
        while got < bits {
            let i = pos / 2;
            if pos % 2 == 0 && i != start && i < 64 && self.refs >> i & 1 == 1 {
                pos += 2;
                continue;
            }
            let word = self.words.get(i).copied().unwrap_or(0).to_be_bytes();
            out = out << 8 | word[pos % 2] as u32;
            got += 8;
            pos += 1;
        }
        out << (32 - bits)
    }

    fn value(&self, mode: u16, byte: usize) -> f64 {
        if mode & 3 == 0 { 0.0 } else { raw(self.take(byte, 8 + 8 * (mode & 3) as usize)) }
    }
}

/// The DSP's number format: sign, 2-bit scale, 29-bit mantissa.
pub fn raw(w: u32) -> f64 {
    let scale = (w >> 29 & 3) as i32;
    let v = (w & 0x1fff_ffff) as f64 / (1u64 << (32 - 4 * scale)) as f64;
    if w >> 31 == 1 { -v } else { v }
}

pub fn to_raw(v: f64) -> u32 {
    let m = v.abs();
    let sign = (v < 0.0) as u32;
    for s in 0..4u32 {
        let k = (m * (1u64 << (32 - 4 * s)) as f64) as u64;
        if k < 1 << 29 {
            return sign << 31 | s << 29 | k as u32;
        }
    }
    sign << 31 | 0x7fff_ffff
}

pub fn decode(words: &[u16]) -> Insn {
    let Some(&head) = words.first() else { return Insn { bad: true, ..Insn::default() } };
    let len = (head & 31) as usize;
    if len == 0 {
        // Nothing more this sample: every closing section runs into a zero word.
        return Insn { ops: vec![(Op::Halt, 0)], len: 1, ..Insn::default() };
    }
    let body = &words[1..len.min(words.len())];
    let Some(class) = class(head >> 5) else {
        return Insn { len: len as u16, bad: true, ..Insn::default() };
    };
    // Without a second letter for them, the MAC's second words come first in the slots.
    let shape = class.trim_end_matches('N');
    if body.len() < shape.len() {
        return Insn { len: len as u16, bad: true, ..Insn::default() };
    }
    let (units, slots) = body.split_at(shape.len());
    let macs: Vec<u16> = slots.iter().copied().take(shape.matches('M').count()).collect();
    let mut refs = 0u64;
    for (k, &w) in shape.bytes().zip(units) {
        if k == b'T' && matches!(w >> 4 & 0xff, 0xfe | 0xff) {
            refs |= 1 << ((w & 15) >> 1);
        }
    }
    let imm = Stream { words: slots, refs };
    let is_jump = |w: u16| matches!(w & 0xfff0, 0x80 | 0x90) || w & 0xc0ff == 0xa0 || w == 0xf8;
    let mut ops: Vec<(Op, u8)> = vec![];
    let mut unit_op = vec![];
    let mut next_mac = 0;
    // Units are numbered with every transfer after the arithmetic.
    let order = (0..units.len())
        .filter(|&i| matches!(shape.as_bytes()[i], b'A' | b'B' | b'M') || shape.as_bytes()[i] == b'C' && is_jump(units[i]))
        .chain((0..units.len()).filter(|&i| shape.as_bytes()[i] == b'T'));
    for i in order {
        let w = units[i];
        let unit = unit_op.len() as u8 + 1;
        let mode = w >> 4 & 3;
        let op = match shape.as_bytes()[i] {
            b'A' => unit_a(w, imm.value(mode, w as usize & 15)),
            b'B' => {
                let special = w >> 12 >= 8 && (w >> 8 & 15 == 0xf || w >> 8 & 15 == 0xe && w >> 6 & 3 == 2);
                Op::B { w, y: if special { 0.0 } else { imm.value(mode, w as usize & 15) } }
            }
            b'M' => {
                let w2 = macs.get(next_mac).copied().unwrap_or(0);
                next_mac += 1;
                multiply(
                    w,
                    w2,
                    imm.value(mode, w as usize & 15),
                    imm.value(w2 >> 10, (w2 >> 6 & 7) as usize + if w2 >> 9 & 1 == 1 { 8 } else { 0 }),
                    imm.value(w2 >> 4, w2 as usize & 15),
                )
            }
            b'C' => {
                let (flag, not) = ((w >> 9 & 31) as u8, w >> 8 & 1 == 1);
                match w & 0xf0 {
                    0xf0 => Op::Return,
                    0x90 => {
                        // Relative to the next instruction; resolved to absolute by the caller.
                        Op::Jump { to: (imm.take(w as usize & 15, 16) >> 16) as u16, call: false, flag: 0xff, not }
                    }
                    k => Op::Jump { to: (imm.take(w as usize & 15, 16) >> 16) as u16, call: k == 0xa0, flag, not },
                }
            }
            _ => transfer(w, slots),
        };
        unit_op.push(ops.len());
        ops.push((op, unit));
    }
    let mut conds = vec![];
    for (k, &w) in shape.bytes().zip(units) {
        if k != b'C' {
            continue;
        }
        if w >> 8 == 0x40 {
            let (h, mode, y) = ((4 + (w >> 6 & 3)) as u8, w >> 4 & 3, w & 15);
            let value = match mode {
                0 | 3 => 0.0,
                _ => (imm.take(y as usize, 8 + 8 * mode as usize) >> (24 - 8 * mode)) as f64 / 16384.0,
            };
            if mode != 3 {
                ops.push((Op::Address { h, reg: if mode == 0 { y as u8 } else { 8 }, value }, 0));
            }
            continue;
        }
        if is_jump(w) {
            continue;
        }
        conds.push((w, Cond { flag: (w >> 9 & 31) as u8, not: w >> 8 & 1 == 1, skip: [0; 2] }));
    }
    // Condition words count the arithmetic first, then every condition but the last, then the transfers.
    // A condition can only be named by a later one, so the last has no number.
    let sums = shape.bytes().zip(units).filter(|&(k, &w)| matches!(k, b'A' | b'B' | b'M') || k == b'C' && is_jump(w)).count();
    let named = conds.len().saturating_sub(1);
    let unit = |n: u16| {
        let n = (n as usize).wrapping_sub(1);
        let at = if n < sums { n } else { n.checked_sub(named).filter(|&n| n >= sums)? };
        unit_op.get(at).map(|&op| 1u32 << op)
    };
    let arms: Vec<u32> = conds.iter().map(|c| unit(c.0 >> 4 & 7).unwrap_or(0) | unit(c.0 & 7).unwrap_or(0)).collect();
    let conds = conds.into_iter().map(|(w, cond)| {
        let pick = |u: u16, other: u16| {
            if u == 0 || other & 8 != 0 {
                return 0;
            }
            // Leaving out a condition leaves out both of its choices, which is how a program picks one
            // of three.
            unit(u).or_else(|| arms.get((u as usize).wrapping_sub(sums + 1)).copied()).unwrap_or(0)
        };
        let (a, b) = (w >> 4 & 15, w & 15);
        Cond { skip: [pick(a, b), pick(b, a)], ..cond }
    }).collect();
    Insn { ops, conds, len: len as u16, bad: false }
}

fn transfer(w: u16, slots: &[u16]) -> Op {
    let (reg, y) = ((w >> 12) as u8, w & 15);
    match w >> 4 & 0xff {
        m @ (0xfe | 0xff) => match slots.get(y as usize >> 1) {
            Some(&at) if m == 0xfe => Op::Mem { reg, at },
            Some(&at) => Op::Section { reg, at },
            None => Op::Unknown { w },
        },
        m @ 0x60..=0x6f => Op::Mailbox { reg, h: 4 + (m >> 2 & 3) as u8, at: (m & 3) << 4 | y },
        0x28 => Op::Ring { reg, at: y },
        0x9b => Op::Flags { group: if (9..=13).contains(&reg) { reg - 8 } else { 0 }, unit: y as u8 },
        m @ 0xd0..=0xd7 => Op::Table { reg, h: 0, at: (m & 7) << 4 | y },
        // d8 is only seen paired with a da store of the same word.
        0xd8 | 0xda | 0xde => Op::Table { reg, h: 6, at: y },
        0xdb | 0xdf => Op::Table { reg, h: 7, at: y },
        m @ (0xa8 | 0xa9) if reg < 8 => Op::Tap { reg, large: m == 0xa9, to: y },
        _ => Op::Unknown { w },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_multiplies_with_second_products_both_write() {
        // r1 = r4·r5 + r4 + r3 and r2 = r6·r5 - r6 + r3.
        let insn = decode(&[0x1005, 0x1d0d, 0x2d8d, 0x4003, 0xe003]);
        let sums: Vec<_> = insn.ops.iter().map(|(op, _)| match op {
            Op::Sum(s) => (s.d, s.p.reg, s.q.reg, s.r.sign, s.r.reg, s.s.imm, s.t.reg, s.writes),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(sums, [(1, 4, 5, 1.0, 4, 1.0, 3, true), (2, 6, 5, -1.0, 6, 1.0, 3, true)]);
    }

    #[test]
    fn leaving_out_a_condition_leaves_out_both_its_choices() {
        // Three products, a choice between the second and third, and a choice between
        // the first and that choice.
        let insn = decode(&[0xad06, 0x1445, 0x1446, 0x1447, 0x0623, 0x0a14]);
        assert_eq!(insn.conds.iter().map(|c| (c.flag, c.skip)).collect::<Vec<_>>(), [(3, [2, 4]), (5, [1, 2 | 4])]);
    }
    #[test]
    fn two_conditions_cover_two_transfers() {
        // Both or neither.
        let insn = decode(&[0x7607, 0x0520, 0x0530, 0x2ff0, 0x3ff2, 0x0100, 0x0102]);
        assert_eq!(insn.conds.iter().map(|c| c.skip).collect::<Vec<_>>(), [[1, 0], [2, 0]]);
    }

    #[test]
    fn a_condition_is_numbered_before_the_transfers() {
        // The last condition covers the first one's choice, not the flags. Read the other way, the envelope
        // of a sampled drum never leaves its attack and doesn't fade.
        let insn = decode(&[0xc008, 0x2050, 0x8001, 0x0410, 0x0630, 0xa9b1, 0x2000, 0x0000]);
        assert_eq!(insn.conds.iter().map(|c| (c.flag, c.skip)).collect::<Vec<_>>(), [(2, [1, 0]), (3, [1, 0])]);
    }
}
