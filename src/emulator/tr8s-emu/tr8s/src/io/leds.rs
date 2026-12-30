//! The LED driver: an I2C chip with IS31FL3733-style commands on serial channel 0.
//!
//! Writes are (register, value...) at address 0xA0. 0xFE = 0xC5 unlocks the page register 0xFD.
//! Page 0 holds on/off bits, page 1 brightness, page 2 breathing modes, page 3 configuration.

pub struct Leds {
    unlocked: bool,
    page: u8,
    pub on: [u8; 24],
    pub pwm: [u8; 192],
    pub mode: [u8; 192],
    pub config: [u8; 32],
    pub writes: u64,
}

impl Default for Leds {
    fn default() -> Self {
        Leds { unlocked: false, page: 0, on: [0; 24], pwm: [0; 192], mode: [0; 192], config: [0; 32], writes: 0 }
    }
}

impl Leds {
    /// A bus write, without the address byte.
    pub fn write(&mut self, bytes: &[u8]) {
        let Some((&reg, data)) = bytes.split_first() else { return };
        self.writes += 1;
        for (i, &v) in data.iter().enumerate() {
            let r = reg.wrapping_add(i as u8);
            match r {
                0xfe => self.unlocked = v == 0xc5,
                0xfd => {
                    if std::mem::take(&mut self.unlocked) {
                        self.page = v;
                    }
                }
                _ => match self.page {
                    0 if (r as usize) < 24 => self.on[r as usize] = v,
                    1 if (r as usize) < 192 => self.pwm[r as usize] = v,
                    2 if (r as usize) < 192 => self.mode[r as usize] = v,
                    3 if (r as usize) < 32 => self.config[r as usize] = v,
                    _ => {}
                },
            }
        }
    }

    /// Brightness of an output, 0 to 255.
    pub fn level(&self, n: usize) -> u8 {
        if self.config[0] & 1 == 1 && self.on[n / 8] >> (n % 8) & 1 == 1 { self.pwm[n] } else { 0 }
    }
}
