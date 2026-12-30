//! Thumb-2 (ARMv7E-M with single-precision FPU) decoder.
//!
//! Instructions are decoded once per address into [`Insn`] and cached by the bus, so PC-relative
//! operands are already absolute here.

/// Writes to this register go nowhere; it lets TST/CMP share the code for AND/SUB.
pub const SINK: u8 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum Op {
    /// Cache slot not decoded yet. Must stay zero: the cache is allocated zeroed.
    #[default]
    Empty = 0,
    Undefined,
    // Data processing. I: immediate, R: register shifted by immediate.
    AndI, BicI, OrrI, OrnI, EorI, MovI, MvnI, AddI, AdcI, SbcI, SubI, RsbI,
    AndR, BicR, OrrR, OrnR, EorR, MovR, MvnR, AddR, AdcR, SbcR, SubR, RsbR,
    Pkh,
    ShiftReg,
    MovImm32, Movt, MovPc, AddPc,
    // Loads and stores. I: immediate offset, R: register offset.
    /// `LdrI` at the start of a loop that waits, of the kind in `ra`. Only `Bus` makes these.
    LdrWait,
    LdrI, LdrhI, LdrbI, LdrshI, LdrsbI, StrI, StrhI, StrbI,
    LdrR, LdrhR, LdrbR, LdrshR, LdrsbR, StrR, StrhR, StrbR,
    LdrLit, LdrhLit, LdrbLit, LdrshLit, LdrsbLit,
    Ldrd, Strd, LdmIa, LdmDb, StmIa, StmDb,
    Ldrex, Ldrexb, Ldrexh, Strex, Strexb, Strexh, Clrex,
    // Branches and system.
    B, Bcond, Bl, Bx, Blx, Cbz, Cbnz, Tbb, Tbh, It,
    Nop, Wfi, Wfe, Sev, Cps, Mrs, Msr, Svc, Bkpt,
    // Bit fields, extends, saturation.
    Sbfx, Ubfx, Bfi, Bfc, Ssat, Usat, Ssat16, Usat16,
    Sxth, Uxth, Sxtb, Uxtb, Sxtb16, Uxtb16,
    Clz, Rbit, Rev, Rev16, Revsh, Sel,
    Qadd, Qdadd, Qsub, Qdsub, Parallel,
    // Multiply and divide.
    Mul, Mla, Mls, SmlaXy, Smlad, SmlawY, Smlsd, Smmla, Smmls, Usada8,
    Smull, Umull, Smlal, Umlal, Umaal, SmlalXy, Smlald, Smlsld, Sdiv, Udiv,
    // Floating point.
    Vldr, Vstr, Vldm, Vstm, VmovToS, VmovFromS, VmovToSS, VmovFromSS, Vmrs, Vmsr,
    Vmla, Vmls, Vnmla, Vnmls, Vmul, Vnmul, Vadd, Vsub, Vdiv, Vfma, Vfms, Vfnma, Vfnms,
    VmovImm, Vmov, Vabs, Vneg, Vsqrt, Vcmp, VcmpZero, VcvtFromInt, VcvtToInt, VcvtFixed, VcvtHalf,
}

/// Flag behaviour: never, always, or only outside an IT block.
pub const S_NO: u8 = 0;
pub const S_YES: u8 = 1;
pub const S_OUTSIDE_IT: u8 = 2;

// Index modes for immediate-offset memory operations (in `s`).
pub const PRE: u8 = 1;
pub const WBACK: u8 = 2;

pub const LSL: u8 = 0;
pub const LSR: u8 = 1;
pub const ASR: u8 = 2;
pub const ROR: u8 = 3;
pub const RRX: u8 = 4;

#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Insn {
    pub op: Op,
    pub len: u8,
    pub rd: u8,
    pub rn: u8,
    pub rm: u8,
    pub ra: u8,
    pub s: u8,
    /// Shift type.
    pub st: u8,
    /// Shift amount, or for immediates 1 when the carry flag takes bit 31.
    pub sa: u8,
    pub imm: u32,
}

fn sext(v: u32, bits: u32) -> u32 {
    ((v << (32 - bits)) as i32 >> (32 - bits)) as u32
}

/// ThumbExpandImm: (value, carry is taken from bit 31).
fn expand_imm(imm12: u32) -> (u32, u8) {
    let b = imm12 & 0xff;
    match imm12 >> 8 {
        0 => (b, 0),
        1 => (b << 16 | b, 0),
        2 => (b << 24 | b << 8, 0),
        3 => (b << 24 | b << 16 | b << 8 | b, 0),
        _ => ((0x80 | imm12 & 0x7f).rotate_right(imm12 >> 7), 1),
    }
}

/// DecodeImmShift: zero means 32 for right shifts, and RRX for ROR.
fn imm_shift(ty: u32, n: u32) -> (u8, u8) {
    match (ty, n) {
        (1, 0) => (LSR, 32),
        (2, 0) => (ASR, 32),
        (3, 0) => (RRX, 1),
        (t, n) => (t as u8, n as u8),
    }
}

const DP_IMM: [Op; 16] = {
    use Op::*;
    [AndI, BicI, OrrI, OrnI, EorI, Undefined, Undefined, Undefined, AddI, Undefined, AdcI, SbcI, Undefined, SubI, RsbI, Undefined]
};
const DP_REG: [Op; 16] = {
    use Op::*;
    [AndR, BicR, OrrR, OrnR, EorR, Undefined, Pkh, Undefined, AddR, Undefined, AdcR, SbcR, Undefined, SubR, RsbR, Undefined]
};

pub fn is_wide(hw1: u16) -> bool {
    hw1 >> 11 >= 0b11101
}

pub fn decode(pc: u32, hw1: u16, hw2: u16) -> Insn {
    if is_wide(hw1) {
        let mut i = wide(pc, hw1 as u32, hw2 as u32);
        i.len = 4;
        i
    } else {
        let mut i = narrow(pc, hw1 as u32);
        i.len = 2;
        i
    }
}

fn narrow(pc: u32, w: u32) -> Insn {
    use Op::*;
    let lo = |sh: u32| (w >> sh & 7) as u8;
    let d = Insn::default();
    let base = pc.wrapping_add(4);
    match w >> 11 {
        0b00000..=0b00010 => {
            let (st, sa) = imm_shift(w >> 11, w >> 6 & 31);
            Insn { op: MovR, rd: lo(0), rm: lo(3), st, sa, s: S_OUTSIDE_IT, ..d }
        }
        0b00011 => {
            let op = [AddR, SubR, AddI, SubI][(w >> 9 & 3) as usize];
            Insn { op, rd: lo(0), rn: lo(3), rm: lo(6), imm: w >> 6 & 7, s: S_OUTSIDE_IT, ..d }
        }
        0b00100 => Insn { op: MovI, rd: lo(8), imm: w & 0xff, s: S_OUTSIDE_IT, ..d },
        0b00101 => Insn { op: SubI, rd: SINK, rn: lo(8), imm: w & 0xff, s: S_YES, ..d },
        0b00110 => Insn { op: AddI, rd: lo(8), rn: lo(8), imm: w & 0xff, s: S_OUTSIDE_IT, ..d },
        0b00111 => Insn { op: SubI, rd: lo(8), rn: lo(8), imm: w & 0xff, s: S_OUTSIDE_IT, ..d },
        0b01000 if w >> 10 & 1 == 0 => {
            let (rdn, rm) = (lo(0), lo(3));
            let dp = |op| Insn { op, rd: rdn, rn: rdn, rm, s: S_OUTSIDE_IT, ..d };
            let sh = |st| Insn { op: ShiftReg, rd: rdn, rn: rdn, rm, st, s: S_OUTSIDE_IT, ..d };
            let test = |op| Insn { op, rd: SINK, rn: rdn, rm, s: S_YES, ..d };
            match w >> 6 & 15 {
                0 => dp(AndR),
                1 => dp(EorR),
                2 => sh(LSL),
                3 => sh(LSR),
                4 => sh(ASR),
                5 => dp(AdcR),
                6 => dp(SbcR),
                7 => sh(ROR),
                8 => test(AndR),
                9 => Insn { op: RsbI, rd: rdn, rn: rm, imm: 0, s: S_OUTSIDE_IT, ..d },
                10 => test(SubR),
                11 => test(AddR),
                12 => dp(OrrR),
                13 => Insn { op: Mul, rd: rdn, rn: rm, rm: rdn, s: S_OUTSIDE_IT, ..d },
                14 => dp(BicR),
                _ => dp(MvnR),
            }
        }
        0b01000 => {
            let rdn = (w & 7 | w >> 4 & 8) as u8;
            let rm = (w >> 3 & 15) as u8;
            match w >> 8 & 3 {
                0 if rdn == 15 => Insn { op: AddPc, rm, ..d },
                0 => Insn { op: AddR, rd: rdn, rn: rdn, rm, ..d },
                1 => Insn { op: SubR, rd: SINK, rn: rdn, rm, s: S_YES, ..d },
                2 if rdn == 15 => Insn { op: MovPc, rm, ..d },
                2 => Insn { op: MovR, rd: rdn, rm, ..d },
                _ => Insn { op: if w >> 7 & 1 == 1 { Blx } else { Bx }, rm, ..d },
            }
        }
        0b01001 => Insn { op: LdrLit, rd: lo(8), imm: (base & !3) + ((w & 0xff) << 2), ..d },
        0b01010 | 0b01011 => {
            let op = [StrR, StrhR, StrbR, LdrsbR, LdrR, LdrhR, LdrbR, LdrshR][(w >> 9 & 7) as usize];
            Insn { op, rd: lo(0), rn: lo(3), rm: lo(6), ..d }
        }
        0b01100..=0b10001 => {
            let i5 = w >> 6 & 31;
            let (op, imm) = match w >> 11 {
                0b01100 => (StrI, i5 << 2),
                0b01101 => (LdrI, i5 << 2),
                0b01110 => (StrbI, i5),
                0b01111 => (LdrbI, i5),
                0b10000 => (StrhI, i5 << 1),
                _ => (LdrhI, i5 << 1),
            };
            Insn { op, rd: lo(0), rn: lo(3), imm, s: PRE, ..d }
        }
        0b10010 => Insn { op: StrI, rd: lo(8), rn: 13, imm: (w & 0xff) << 2, s: PRE, ..d },
        0b10011 => Insn { op: LdrI, rd: lo(8), rn: 13, imm: (w & 0xff) << 2, s: PRE, ..d },
        0b10100 => Insn { op: MovImm32, rd: lo(8), imm: (base & !3) + ((w & 0xff) << 2), ..d },
        0b10101 => Insn { op: AddI, rd: lo(8), rn: 13, imm: (w & 0xff) << 2, ..d },
        0b10110 | 0b10111 => misc16(pc, w),
        0b11000 => Insn { op: StmIa, rn: lo(8), imm: w & 0xff, s: WBACK, ..d },
        0b11001 => {
            let wb = if w >> (w >> 8 & 7) & 1 == 0 { WBACK } else { 0 };
            Insn { op: LdmIa, rn: lo(8), imm: w & 0xff, s: wb, ..d }
        }
        0b11010 | 0b11011 => match w >> 8 & 15 {
            14 => Insn { op: Undefined, imm: w & 0xff, ..d },
            15 => Insn { op: Svc, imm: w & 0xff, ..d },
            c => Insn { op: Bcond, ra: c as u8, imm: base.wrapping_add(sext(w & 0xff, 8) << 1), ..d },
        },
        0b11100 => Insn { op: B, imm: base.wrapping_add(sext(w & 0x7ff, 11) << 1), ..d },
        _ => Insn { op: Undefined, ..d },
    }
}

fn misc16(pc: u32, w: u32) -> Insn {
    use Op::*;
    let d = Insn::default();
    let lo = |sh: u32| (w >> sh & 7) as u8;
    match w >> 8 & 15 {
        0 => Insn { op: if w >> 7 & 1 == 1 { SubI } else { AddI }, rd: 13, rn: 13, imm: (w & 0x7f) << 2, ..d },
        1 | 3 | 9 | 11 => {
            let off = (w >> 9 & 1) << 6 | (w >> 3 & 31) << 1;
            Insn { op: if w >> 11 & 1 == 1 { Cbnz } else { Cbz }, rn: lo(0), imm: pc.wrapping_add(4 + off), ..d }
        }
        2 => Insn { op: [Sxth, Sxtb, Uxth, Uxtb][(w >> 6 & 3) as usize], rd: lo(0), rn: 15, rm: lo(3), ..d },
        4 | 5 => Insn { op: StmDb, rn: 13, imm: w & 0xff | (w >> 8 & 1) << 14, s: WBACK, ..d },
        6 if w & 0xe8 == 0x60 => Insn { op: Cps, imm: w & 0x1f, ..d },
        10 => {
            let op = [Rev, Rev16, Undefined, Revsh][(w >> 6 & 3) as usize];
            Insn { op, rd: lo(0), rm: lo(3), ..d }
        }
        12 | 13 => Insn { op: LdmIa, rn: 13, imm: w & 0xff | (w >> 8 & 1) << 15, s: WBACK, ..d },
        14 => Insn { op: Bkpt, imm: w & 0xff, ..d },
        15 if w & 15 != 0 => Insn { op: It, imm: w & 0xff, ..d },
        15 => Insn { op: match w >> 4 & 15 { 2 => Wfe, 3 => Wfi, 4 => Sev, _ => Nop }, ..d },
        _ => Insn { op: Undefined, ..d },
    }
}

fn wide(pc: u32, a: u32, b: u32) -> Insn {
    use Op::*;
    let d = Insn::default();
    let rn = (a & 15) as u8;
    let rt = (b >> 12 & 15) as u8;
    let rd = (b >> 8 & 15) as u8;
    let rm = (b & 15) as u8;
    let undef = Insn { op: Undefined, ..d };
    if a >> 8 & 0xc == 0xc && a >> 9 & 7 >= 6 && matches!(b >> 8 & 15, 10 | 11) {
        return vfp(pc, a, b);
    }
    match a >> 9 & 15 {
        // 1110 100x: load/store multiple, dual, exclusive, table branch.
        0b0100 => {
            if a >> 6 & 1 == 0 {
                let load = a >> 4 & 1 == 1;
                let s = if a >> 5 & 1 == 1 { WBACK } else { 0 };
                let op = match (a >> 7 & 3, load) {
                    (1, true) => LdmIa,
                    (1, false) => StmIa,
                    (2, true) => LdmDb,
                    (2, false) => StmDb,
                    _ => return undef,
                };
                return Insn { op, rn, imm: b, s, ..d };
            }
            let (p, u, w, l) = (a >> 8 & 1, a >> 7 & 1, a >> 5 & 1, a >> 4 & 1);
            let off = (b & 0xff) << 2;
            if p == 1 || w == 1 {
                let s = (p as u8) * PRE | (w as u8) * WBACK;
                let imm = if u == 1 { off } else { off.wrapping_neg() };
                return Insn { op: if l == 1 { Ldrd } else { Strd }, rd: rt, ra: rd, rn, imm, s, ..d };
            }
            match (u, l) {
                (0, 0) => Insn { op: Strex, rd, ra: rt, rn, imm: off, ..d },
                (0, 1) => Insn { op: Ldrex, rd: rt, rn, imm: off, ..d },
                (1, 0) => match b >> 4 & 15 {
                    4 => Insn { op: Strexb, rd: rm, ra: rt, rn, ..d },
                    5 => Insn { op: Strexh, rd: rm, ra: rt, rn, ..d },
                    _ => undef,
                },
                _ => match b >> 4 & 15 {
                    0 => Insn { op: Tbb, rn, rm, ..d },
                    1 => Insn { op: Tbh, rn, rm, ..d },
                    4 => Insn { op: Ldrexb, rd: rt, rn, ..d },
                    5 => Insn { op: Ldrexh, rd: rt, rn, ..d },
                    _ => undef,
                },
            }
        }
        // 1110 101x: data processing, shifted register.
        0b0101 => {
            let opc = a >> 5 & 15;
            let s = (a >> 4 & 1) as u8;
            let (st, sa) = imm_shift(b >> 4 & 3, (b >> 12 & 7) << 2 | b >> 6 & 3);
            let mut i = Insn { op: DP_REG[opc as usize], rd, rn, rm, s, st, sa, ..d };
            if rd == 15 && s == 1 {
                i.rd = SINK;
            }
            if rn == 15 && opc == 2 {
                i.op = MovR;
            }
            if rn == 15 && opc == 3 {
                i.op = MvnR;
            }
            i
        }
        // 1111 0x: immediates and branches.
        0b1000..=0b1011 => {
            if b >> 15 == 1 {
                return branch(pc, a, b);
            }
            let i12 = (a >> 10 & 1) << 11 | (b >> 12 & 7) << 8 | b & 0xff;
            if a >> 9 & 1 == 0 {
                let opc = a >> 5 & 15;
                let s = (a >> 4 & 1) as u8;
                let (imm, sa) = expand_imm(i12);
                let mut i = Insn { op: DP_IMM[opc as usize], rd, rn, s, imm, sa, ..d };
                if rd == 15 && s == 1 {
                    i.rd = SINK;
                }
                if rn == 15 && opc == 2 {
                    i.op = MovI;
                }
                if rn == 15 && opc == 3 {
                    i.op = MvnI;
                }
                return i;
            }
            let imm16 = (a & 15) << 12 | i12;
            let lsb = ((b >> 12 & 7) << 2 | b >> 6 & 3) as u8;
            let pcbase = pc.wrapping_add(4) & !3;
            match a >> 4 & 31 {
                0 if rn == 15 => Insn { op: MovImm32, rd, imm: pcbase + i12, ..d },
                0 => Insn { op: AddI, rd, rn, imm: i12, ..d },
                0b01010 if rn == 15 => Insn { op: MovImm32, rd, imm: pcbase - i12, ..d },
                0b01010 => Insn { op: SubI, rd, rn, imm: i12, ..d },
                0b00100 => Insn { op: MovImm32, rd, imm: imm16, ..d },
                0b01100 => Insn { op: Movt, rd, imm: imm16, ..d },
                o @ (0b10000 | 0b10010 | 0b11000 | 0b11010) => {
                    let signed = o & 8 == 0;
                    if o & 2 != 0 && lsb == 0 {
                        return Insn { op: if signed { Ssat16 } else { Usat16 }, rd, rn, imm: b & 31, ..d };
                    }
                    let (st, sa) = if o & 2 != 0 { (ASR, lsb) } else { (LSL, lsb) };
                    Insn { op: if signed { Ssat } else { Usat }, rd, rn, st, sa, imm: b & 31, ..d }
                }
                0b10100 => Insn { op: Sbfx, rd, rn, sa: lsb, imm: (b & 31) + 1, ..d },
                0b11100 => Insn { op: Ubfx, rd, rn, sa: lsb, imm: (b & 31) + 1, ..d },
                0b10110 => {
                    let mask = ((1u64 << ((b & 31) + 1)) - 1) as u32 & (u32::MAX << lsb);
                    Insn { op: if rn == 15 { Bfc } else { Bfi }, rd, rn, sa: lsb, imm: mask, ..d }
                }
                _ => undef,
            }
        }
        // 1111 100x: single loads and stores.
        0b1100 => memory(pc, a, b),
        // 1111 1010: register shifts, extends, parallel arithmetic. 1111 1011: multiplies.
        0b1101 if a >> 8 & 1 == 0 => {
            if b >> 12 != 15 {
                return undef;
            }
            if a >> 7 & 1 == 0 && b >> 7 & 1 == 0 {
                return Insn { op: ShiftReg, rd, rn, rm, st: (a >> 5 & 3) as u8, s: (a >> 4 & 1) as u8, ..d };
            }
            if a >> 7 & 1 == 0 {
                let op = [Sxth, Uxth, Sxtb16, Uxtb16, Sxtb, Uxtb, Undefined, Undefined][(a >> 4 & 7) as usize];
                return Insn { op, rd, rn, rm, sa: (b >> 4 & 3) as u8 * 8, ..d };
            }
            if b >> 7 & 1 == 0 {
                return Insn { op: Parallel, rd, rn, rm, ra: (a >> 4 & 7) as u8, st: (b >> 4 & 7) as u8, ..d };
            }
            let op = match (a >> 4 & 7, b >> 4 & 3) {
                (0, x) => [Qadd, Qdadd, Qsub, Qdsub][x as usize],
                (1, x) => [Rev, Rev16, Rbit, Revsh][x as usize],
                (2, 0) => Sel,
                (3, 0) => Clz,
                _ => Undefined,
            };
            Insn { op, rd, rn, rm, ..d }
        }
        0b1101 if a >> 7 & 1 == 0 => {
            let st = (b >> 4 & 3) as u8;
            let op = match (a >> 4 & 7, st) {
                (0, 0) if rt == 15 => Mul,
                (0, 0) => Mla,
                (0, 1) => Mls,
                (1, _) => SmlaXy,
                (2, _) => Smlad,
                (3, _) => SmlawY,
                (4, _) => Smlsd,
                (5, _) => Smmla,
                (6, _) => Smmls,
                (7, 0) => Usada8,
                _ => Undefined,
            };
            Insn { op, rd, rn, rm, ra: rt, st, ..d }
        }
        0b1101 => {
            let o2 = b >> 4 & 15;
            let op = match (a >> 4 & 7, o2) {
                (0, 0) => Smull,
                (1, 15) => Sdiv,
                (2, 0) => Umull,
                (3, 15) => Udiv,
                (4, 0) => Smlal,
                (4, 8..=11) => SmlalXy,
                (4, 12 | 13) => Smlald,
                (5, 12 | 13) => Smlsld,
                (6, 0) => Umlal,
                (6, 6) => Umaal,
                _ => Undefined,
            };
            // rd: high result, ra: low result.
            Insn { op, rd, rn, rm, ra: rt, st: (o2 & 3) as u8, ..d }
        }
        _ => undef,
    }
}

fn branch(pc: u32, a: u32, b: u32) -> Insn {
    use Op::*;
    let d = Insn::default();
    let s = a >> 10 & 1;
    let (j1, j2) = (b >> 13 & 1, b >> 11 & 1);
    let base = pc.wrapping_add(4);
    if b >> 12 & 1 == 1 {
        let i1 = !(j1 ^ s) & 1;
        let i2 = !(j2 ^ s) & 1;
        let off = sext(s << 24 | i1 << 23 | i2 << 22 | (a & 0x3ff) << 12 | (b & 0x7ff) << 1, 25);
        return Insn { op: if b >> 14 & 1 == 1 { Bl } else { B }, imm: base.wrapping_add(off), ..d };
    }
    if b >> 14 & 1 == 1 {
        return Insn { op: Undefined, ..d };
    }
    if a >> 7 & 7 != 7 {
        let off = sext(s << 20 | j2 << 19 | j1 << 18 | (a & 0x3f) << 12 | (b & 0x7ff) << 1, 21);
        return Insn { op: Bcond, ra: (a >> 6 & 15) as u8, imm: base.wrapping_add(off), ..d };
    }
    match a >> 4 & 0x7f {
        0b0111000 | 0b0111001 => Insn { op: Msr, rn: (a & 15) as u8, imm: b & 0xff, sa: (b >> 10 & 3) as u8, ..d },
        0b0111010 => Insn { op: match b & 0xff { 2 => Wfe, 3 => Wfi, 4 => Sev, _ => Nop }, ..d },
        0b0111011 => Insn { op: if b >> 4 & 15 == 2 { Clrex } else { Nop }, ..d },
        0b0111110 | 0b0111111 => Insn { op: Mrs, rd: (b >> 8 & 15) as u8, imm: b & 0xff, ..d },
        _ => Insn { op: Undefined, ..d },
    }
}

fn memory(pc: u32, a: u32, b: u32) -> Insn {
    use Op::*;
    let d = Insn::default();
    let rn = (a & 15) as u8;
    let rd = (b >> 12 & 15) as u8;
    let load = a >> 4 & 1 == 1;
    let signed = a >> 8 & 1 == 1;
    let size = a >> 5 & 3;
    let pick = |ops: [Op; 8]| -> Op {
        match (load, signed, size) {
            (true, false, 0) => ops[0],
            (true, false, 1) => ops[1],
            (true, false, 2) => ops[2],
            (true, true, 0) => ops[3],
            (true, true, 1) => ops[4],
            (false, false, 0) => ops[5],
            (false, false, 1) => ops[6],
            (false, false, 2) => ops[7],
            _ => Undefined,
        }
    };
    // PLD and friends.
    if load && rd == 15 && size != 2 {
        return Insn { op: Nop, ..d };
    }
    let imm_ops = [LdrbI, LdrhI, LdrI, LdrsbI, LdrshI, StrbI, StrhI, StrI];
    let reg_ops = [LdrbR, LdrhR, LdrR, LdrsbR, LdrshR, StrbR, StrhR, StrR];
    let lit_ops = [LdrbLit, LdrhLit, LdrLit, LdrsbLit, LdrshLit, Undefined, Undefined, Undefined];
    let i12 = b & 0xfff;
    if rn == 15 {
        let base = pc.wrapping_add(4) & !3;
        let imm = if a >> 7 & 1 == 1 { base + i12 } else { base - i12 };
        return Insn { op: pick(lit_ops), rd, imm, ..d };
    }
    if a >> 7 & 1 == 1 {
        return Insn { op: pick(imm_ops), rd, rn, imm: i12, s: PRE, ..d };
    }
    if b >> 11 & 1 == 0 {
        return Insn { op: pick(reg_ops), rd, rn, rm: (b & 15) as u8, sa: (b >> 4 & 3) as u8, ..d };
    }
    let (p, u, w) = (b >> 10 & 1, b >> 9 & 1, b >> 8 & 1);
    let imm = if u == 1 { b & 0xff } else { (b & 0xff).wrapping_neg() };
    // Unprivileged forms (P=1, U=1, W=0) behave as plain offsets here.
    Insn { op: pick(imm_ops), rd, rn, imm, s: (p as u8) * PRE | (w as u8) * WBACK, ..d }
}

fn vfp(_pc: u32, a: u32, b: u32) -> Insn {
    use Op::*;
    let d = Insn::default();
    let undef = Insn { op: Undefined, ..d };
    let double = b >> 8 & 1 == 1;
    let sd = ((b >> 12 & 15) << 1 | a >> 6 & 1) as u8;
    let sn = ((a & 15) << 1 | b >> 7 & 1) as u8;
    let sm = ((b & 15) << 1 | b >> 5 & 1) as u8;
    let dd = (((a >> 6 & 1) << 4 | b >> 12 & 15) << 1) as u8;
    let rn = (a & 15) as u8;
    let rt = (b >> 12 & 15) as u8;
    if a >> 8 & 15 == 0b1100 || a >> 8 & 15 == 0b1101 {
        // Extension register load/store and 64-bit moves.
        let (p, u, w, l) = (a >> 8 & 1, a >> 7 & 1, a >> 5 & 1, a >> 4 & 1);
        let off = (b & 0xff) << 2;
        if p == 0 && u == 0 {
            if w != 0 || a >> 6 & 1 == 0 {
                return undef;
            }
            let m = if double { (((b >> 5 & 1) << 4 | b & 15) << 1) as u8 } else { sm };
            return Insn { op: if l == 1 { VmovFromSS } else { VmovToSS }, rd: rt, ra: rn, rm: m, ..d };
        }
        let first = if double { dd } else { sd };
        if p == 1 && w == 0 {
            let imm = if u == 1 { off } else { off.wrapping_neg() };
            return Insn { op: if l == 1 { Vldr } else { Vstr }, rd: first, rn, imm, sa: 1 + double as u8, ..d };
        }
        if p == u {
            return undef;
        }
        let count = (b & 0xff) as u8 & if double { 0xfe } else { 0xff };
        // imm: 1 when the transfer runs down from the base.
        return Insn {
            op: if l == 1 { Vldm } else { Vstm },
            rd: first,
            rn,
            sa: count,
            s: if w == 1 { WBACK } else { 0 },
            imm: p,
            ..d
        };
    }
    if b >> 4 & 1 == 1 {
        // Moves between core and extension registers.
        let l = a >> 4 & 1 == 1;
        if double {
            let n = (((b >> 7 & 1) << 4 | a & 15) << 1 | a >> 5 & 1) as u8;
            return Insn { op: if l { VmovFromS } else { VmovToS }, rd: rt, rm: n, ..d };
        }
        return match (a >> 5 & 7, l) {
            (0, true) => Insn { op: VmovFromS, rd: rt, rm: sn, ..d },
            (0, false) => Insn { op: VmovToS, rd: rt, rm: sn, ..d },
            (7, true) => Insn { op: Vmrs, rd: rt, ..d },
            (7, false) => Insn { op: Vmsr, rd: rt, ..d },
            _ => undef,
        };
    }
    if double {
        return undef;
    }
    let opc1 = (a >> 7 & 1) << 2 | a >> 4 & 3;
    let o6 = b >> 6 & 1;
    let three = |op| Insn { op, rd: sd, rn: sn, rm: sm, ..d };
    match (opc1, o6) {
        (0, 0) => three(Vmla),
        (0, _) => three(Vmls),
        (1, 0) => three(Vnmls),
        (1, _) => three(Vnmla),
        (2, 0) => three(Vmul),
        (2, _) => three(Vnmul),
        (3, 0) => three(Vadd),
        (3, _) => three(Vsub),
        (4, 0) => three(Vdiv),
        (5, 0) => three(Vfnms),
        (5, _) => three(Vfnma),
        (6, 0) => three(Vfma),
        (6, _) => three(Vfms),
        (7, 0) => {
            let i = (a & 15) << 4 | b & 15;
            let exp = if i >> 6 & 1 == 1 { 0x1f << 25 } else { 1 << 30 };
            Insn { op: VmovImm, rd: sd, imm: (i >> 7) << 31 | exp | (i & 0x3f) << 19, ..d }
        }
        (7, _) => {
            let t = b >> 7 & 1;
            let two = |op| Insn { op, rd: sd, rm: sm, sa: t as u8, ..d };
            match a & 15 {
                0 => two(if t == 0 { Vmov } else { Vabs }),
                1 => two(if t == 0 { Vneg } else { Vsqrt }),
                2 | 3 => Insn { op: VcvtHalf, rd: sd, rm: sm, sa: t as u8, ra: (a & 1) as u8, ..d },
                4 => two(Vcmp),
                5 => two(VcmpZero),
                8 => two(VcvtFromInt), // sa: signed
                12 | 13 => Insn { op: VcvtToInt, rd: sd, rm: sm, ra: (a & 1) as u8, sa: t as u8, ..d }, // ra: signed, sa: round to zero
                10 | 11 | 14 | 15 => {
                    let size = if t == 1 { 32 } else { 16 };
                    let frac = size - ((b & 15) << 1 | b >> 5 & 1) as i32;
                    // ra: unsigned, st: to fixed, sa: size.
                    Insn { op: VcvtFixed, rd: sd, ra: (a & 1) as u8, st: (a >> 2 & 1) as u8, sa: size as u8, imm: frac as u32, ..d }
                }
                _ => undef,
            }
        }
        _ => undef,
    }
}
