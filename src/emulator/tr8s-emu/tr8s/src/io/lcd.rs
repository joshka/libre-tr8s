//! The 16 x 2 character LCD: an ST7036-class controller on serial channel 7.

#[cfg_attr(feature = "probe", derive(Clone, PartialEq, Eq))]
pub struct Lcd {
    pub ddram: [u8; 128],
    pub cgram: [u8; 64],
    addr: u8,
    cg: bool,
    increment: bool,
    pub on: bool,
    pub cursor: bool,
    pub blink: bool,
    /// Instruction table select.
    is: u8,
    pub contrast: u8,
    pub commands: u64,
    pub writes: u64,
}

impl Default for Lcd {
    fn default() -> Self {
        Lcd {
            ddram: [b' '; 128],
            cgram: [0; 64],
            addr: 0,
            cg: false,
            increment: true,
            on: false,
            cursor: false,
            blink: false,
            is: 0,
            contrast: 0,
            commands: 0,
            writes: 0,
        }
    }
}

impl Lcd {
    fn step(&mut self) {
        let limit = if self.cg { 0x3f } else { 0x7f };
        self.addr = if self.increment { self.addr + 1 } else { self.addr.wrapping_sub(1) } & limit;
    }

    pub fn data(&mut self, b: u8) {
        self.writes += 1;
        if self.cg {
            self.cgram[self.addr as usize & 63] = b;
        } else {
            self.ddram[self.addr as usize & 127] = b;
        }
        self.step();
    }

    pub fn command(&mut self, b: u8) {
        self.commands += 1;
        match b {
            0x80.. => {
                self.addr = b & 0x7f;
                self.cg = false;
            }
            0x40..=0x7f if self.is & 1 == 1 => match b >> 4 {
                7 => self.contrast = self.contrast & 0x30 | b & 15,
                5 => self.contrast = self.contrast & 15 | (b & 3) << 4,
                _ => {}
            },
            0x40..=0x7f => {
                self.addr = b & 0x3f;
                self.cg = true;
            }
            0x20..=0x3f => self.is = b & 3,
            0x10..=0x1f => {}
            0x08..=0x0f => {
                self.on = b & 4 != 0;
                self.cursor = b & 2 != 0;
                self.blink = b & 1 != 0;
            }
            0x04..=0x07 => self.increment = b & 2 != 0,
            0x02 | 0x03 => {
                self.addr = 0;
                self.cg = false;
            }
            0x01 => {
                self.ddram.fill(b' ');
                self.addr = 0;
                self.cg = false;
                self.increment = true;
            }
            0 => {}
        }
    }

    /// Character codes of a row, 0 or 1. Codes 0-15 are the firmware's own glyphs.
    pub fn row(&self, n: usize) -> [u8; 16] {
        self.ddram[n * 0x40..n * 0x40 + 16].try_into().unwrap()
    }

    pub fn text(&self) -> [String; 2] {
        [0, 1].map(|r| self.row(r).iter().map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '\u{fffd}' }).collect())
    }

    /// Column, row and shape of the cursor when shown.
    pub fn cursor_at(&self) -> Option<(usize, usize)> {
        let (r, c) = (self.addr as usize >> 6, self.addr as usize & 0x3f);
        (self.on && !self.cg && (self.cursor || self.blink) && c < 16).then_some((c, r))
    }
}
