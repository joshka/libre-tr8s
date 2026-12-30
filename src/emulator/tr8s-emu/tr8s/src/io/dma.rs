//! The two DMA controllers (0x40001000 and 0x40030000), laid out like the FM4 DMAC.
//!
//! Each channel has DMACA, DMACB, source and destination words from +0x10. One difference
//! from the FM4 manual: DMACA bits 20-22 give a burst length, which transfers to the flash use instead
//! of the block count.

#[derive(Default, Clone, Copy, Debug)]
pub struct Channel {
    pub a: u32,
    pub b: u32,
    pub src: u32,
    pub dst: u32,
}

const ENABLE: u32 = 1 << 31;
const SOFTWARE: u32 = 1 << 29;
const STATUS: u32 = 7 << 16;
const DONE: u32 = 5 << 16;

impl Channel {
    fn width(&self) -> u32 {
        1 << (self.b >> 26 & 3).min(2)
    }

    fn block(&self) -> u32 {
        let beats = match self.a >> 20 & 7 {
            2 | 3 => 4,
            4 | 5 => 8,
            6 | 7 => 16,
            _ => (self.a >> 16 & 15) + 1,
        };
        beats * self.width()
    }

    fn transfer(&self, blocks: u32) -> Transfer {
        Transfer {
            src: self.src,
            dst: self.dst,
            bytes: self.block() * blocks,
            width: self.width(),
            src_inc: self.b >> 25 & 1 == 0,
            dst_inc: self.b >> 24 & 1 == 0,
        }
    }

    fn advance(&mut self, t: &Transfer) {
        if t.src_inc {
            self.src = self.src.wrapping_add(t.bytes);
        }
        if t.dst_inc {
            self.dst = self.dst.wrapping_add(t.bytes);
        }
    }

    fn finish(&mut self) {
        // usbdiag waits for the software trigger to clear. Were it to stay set, each of its replies
        // would take 28 ms, and a TR-8S sent 400 a second.
        self.a &= !(ENABLE | SOFTWARE);
        self.b = self.b & !STATUS | DONE;
    }
}

#[cfg_attr(feature = "probe", derive(Clone))]
pub struct Dma {
    enable: u32,
    pub ch: [Channel; 8],
    extra: Vec<u32>,
}

impl Default for Dma {
    fn default() -> Self {
        Dma { enable: 0, ch: Default::default(), extra: vec![0; 64] }
    }
}

pub struct Transfer {
    pub src: u32,
    pub dst: u32,
    pub bytes: u32,
    pub width: u32,
    pub src_inc: bool,
    pub dst_inc: bool,
}

impl Dma {
    pub fn read(&self, off: u32) -> u32 {
        match off {
            0 => self.enable,
            0x10..0x90 => {
                let c = &self.ch[(off as usize - 0x10) / 16];
                [c.a, c.b, c.src, c.dst][off as usize / 4 % 4]
            }
            _ => self.extra[off as usize / 4],
        }
    }

    /// Returns a transfer to do now if this started a software-triggered one.
    pub fn write(&mut self, off: u32, v: u32) -> Option<Transfer> {
        match off {
            0 => self.enable = v,
            0x10..0x90 => {
                let c = &mut self.ch[(off as usize - 0x10) / 16];
                match off / 4 % 4 {
                    0 => {
                        c.a = v;
                        if v & ENABLE != 0 && v & SOFTWARE != 0 {
                            let t = c.transfer((v & 0xffff) + 1);
                            c.advance(&t);
                            c.finish();
                            return Some(t);
                        }
                    }
                    1 => c.b = v,
                    2 => c.src = v,
                    _ => c.dst = v,
                }
            }
            _ => self.extra[off as usize / 4] = v,
        }
        None
    }

    /// A channel waiting for its device.
    pub fn waiting(&self, n: usize) -> Option<Channel> {
        let c = self.ch[n];
        (c.a & ENABLE != 0 && self.enable & ENABLE != 0).then_some(c)
    }

    /// Take the next block of a waiting channel.
    pub fn take_block(&mut self, n: usize) -> Transfer {
        let c = &mut self.ch[n];
        let t = c.transfer(1);
        c.advance(&t);
        if c.a & 0xffff == 0 { c.finish() } else { c.a -= 1 }
        t
    }

    pub fn interrupt(&self, n: usize) -> bool {
        let c = &self.ch[n];
        // CI: completion interrupt enable.
        c.b >> 19 & 1 == 1 && c.b & STATUS == DONE
    }
}
