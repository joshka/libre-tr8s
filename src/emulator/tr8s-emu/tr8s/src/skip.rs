//! Leaves out turns of the loop in which the firmware waits for the lights, when nothing can come of them.
//!
//! The firmware doesn't sleep while the last lights go out over I2C but counts how often it has looked, which
//! costs the device nothing and us as much as real work. A core runs up to a time slice's end without
//! interrupts and without the other core, so until then every turn is like the last. [`Bus`] marks the
//! first instruction of the loop when it decodes it, and the core then does all turns but one at once. The
//! last one that fits runs as usual, so registers, flags, memory and time are as if all had.

use crate::bus::Bus;
use crate::cpu::Cpu;
use crate::decode::Insn;

/// A stretch of the firmware with a loop in it, known by its checksum. Another version may do it another way: then
/// it runs in full.
struct Known {
    /// Where the loop's turn starts in it, in bytes.
    turn: usize,
    size: usize,
    sum: u64,
}

/// Looks whether the lights are busy, and gives up after many turns.
const LIGHTS: Known = Known { turn: 18, size: 24, sum: 0x5e0b_43cb_df66_4bd5 };
/// Cycles that a turn of it takes.
const LIGHTS_CYCLES: u64 = 8;

impl Known {
    fn is_at(&self, mem: &[u8], at: usize) -> bool {
        at.checked_sub(self.turn).and_then(|from| mem.get(from..from + self.size)).is_some_and(|code| sum(code) == self.sum)
    }
}

/// 64-bit FNV-1a.
fn sum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// Whether a turn of the loop starts at `at`, a 16-bit load of a word.
pub fn waits(mem: &[u8], at: usize) -> bool {
    LIGHTS.is_at(mem, at)
}

impl Cpu {
    /// At the first instruction of a turn, before it does anything. `cycles` counts it already.
    #[cold]
    #[inline(never)]
    pub(crate) fn skip(&mut self, bus: &mut Bus, i: &Insn) {
        let left = (self.skip_to + 1).saturating_sub(self.cycles) / LIGHTS_CYCLES;
        if left < 2 || self.check {
            return;
        }
        let turns = left - 1;
        let flag = self.r[i.rn as usize].wrapping_add(i.imm);
        if self.count(bus, flag, turns) {
            self.cycles += turns * LIGHTS_CYCLES;
            self.skipped += turns;
        }
    }

    fn count(&mut self, bus: &mut Bus, flag: u32, turns: u64) -> bool {
        let (counter, most) = (self.r[13], self.r[7] as i32);
        if !bus.in_ram(flag) || !bus.in_ram(counter) || bus.read32(flag) == 0 {
            return false;
        }
        let count = bus.read32(counter) as i32;
        let to = count.checked_add(turns as i32).filter(|to| *to < most);
        to.inspect(|&to| bus.write32(counter, to as u32)).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_loop_is_found_only_where_its_turn_starts() {
        let mem: Vec<u8> = (0..64).collect();
        let known = Known { turn: 6, size: 20, sum: sum(&mem[10..30]) };
        assert_eq!((0..100).filter(|&at| known.is_at(&mem, at)).collect::<Vec<_>>(), [16]);
        // The published value for one letter.
        assert_eq!(sum(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
