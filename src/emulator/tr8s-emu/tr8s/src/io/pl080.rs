//! An ARM PrimeCell PL080 DMA controller. Core 1 loads the DSP programs with the one at
//! 0x40031000, as linked lists in RAM; its interrupt is number 18.
use super::dma::Transfer;

#[derive(Default)]
#[cfg_attr(feature = "probe", derive(Clone))]
pub struct Pl080 {
    regs: std::collections::BTreeMap<u32, u32>,
    /// Channels whose terminal-count interrupt is raised.
    done: u32,
    /// Channels started and not yet run.
    pub start: u32,
    pub transfers: u64,
}

impl Pl080 {
    fn reg(&self, off: u32) -> u32 {
        self.regs.get(&off).copied().unwrap_or(0)
    }

    pub fn read(&self, off: u32) -> u32 {
        match off {
            0x00 | 0x04 | 0x14 => self.done,
            _ => self.reg(off),
        }
    }

    pub fn write(&mut self, off: u32, v: u32) {
        self.regs.insert(off, v);
        match off {
            0x08 => self.done &= !v,
            0x100..0x200 if off & 0x1f == 0x10 && v & 1 == 1 => self.start |= 1 << ((off - 0x100) / 0x20),
            _ => {}
        }
    }

    /// Run the next list item of channel `n`; `item` reads a word of RAM.
    pub fn step(&mut self, n: u32, mut item: impl FnMut(u32) -> u32) -> Transfer {
        let base = 0x100 + n * 0x20;
        let [src, dst, next, control] = [0, 4, 8, 12].map(|o| self.reg(base + o));
        let width = 1 << (control >> 18 & 7).min(2);
        let t = Transfer {
            src,
            dst,
            bytes: (control & 0xfff) * width,
            width,
            src_inc: control >> 26 & 1 == 1,
            dst_inc: control >> 27 & 1 == 1,
        };
        self.transfers += 1;
        if control >> 31 == 1 {
            self.done |= 1 << n;
        }
        if next & !3 == 0 {
            let config = self.reg(base + 0x10) & !1;
            self.regs.insert(base + 0x10, config);
            self.start &= !(1 << n);
        } else {
            for o in 0..4 {
                self.regs.insert(base + 4 * o, item((next & !3) + 4 * o));
            }
        }
        t
    }

    pub fn interrupt(&self) -> bool {
        (0..8).any(|n| self.done >> n & 1 == 1 && self.reg(0x110 + n * 0x20) >> 15 & 1 == 1)
    }
}
