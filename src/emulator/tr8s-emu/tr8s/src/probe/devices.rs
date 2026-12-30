//! Record observable I/O without changing live devices.
//!
//! This deliberately has a small allowlist. Clocks do not advance, output
//! writes are compared in order, and unsupported read-after-write effects
//! reject the call. The live board never polls devices as a result of replay.
use super::{Error, Journal};
use crate::{
    dsp,
    io::{self, Io, dma::Dma, flash, lcd::Lcd, panel::Panel, pl080::Pl080, sd::Sd, serial, tempo},
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceAccess {
    /// Address, width in bytes, returned value.
    Read(u32, u32, u32),
    /// Address, width in bytes, written value.
    Write(u32, u32, u32),
}

const PANEL: u32 = 0x4002_6218;
const DMA0: u32 = 0x4000_1000;
const NOR_ADDRESS: u32 = 0x4110_00e0;
const NOR_DATA: u32 = 0x4110_00e8;

#[derive(Default)]
pub(super) struct Devices {
    pub trace: Vec<DeviceAccess>,
    registers: BTreeMap<u32, u32>,
    dsp: dsp::shadow::Shadow,
    serial: BTreeMap<usize, serial::Serial>,
    pub lcd_cycle: Option<u64>,
    lcd: Option<Box<Lcd>>,
    panel: Option<Box<Panel>>,
    card_dma: Option<Box<Dma>>,
    sd: Option<Box<Sd>>,
    crc: Option<u32>,
    qspi: Option<Box<flash::Controller>>,
    nor_addr: Option<u32>,
    nor_data: Option<u32>,
    tempo: Option<tempo::Tempo>,
    dma: Option<Pl080>,
}

fn mask(size: u32) -> u32 {
    u32::MAX >> (32 - 8 * size)
}

impl Devices {
    // Clone only on first access. Direct mode includes a destructive FIFO
    // read and a transfer length counter. Both are private to this probe.
    fn qspi(&mut self, io: &Io) -> &mut flash::Controller {
        self.qspi.get_or_insert_with(|| Box::new(io.qspi.clone()))
    }

    // The copy still holds the live card, so only `Sd::settings` may reach it.
    fn sd(&mut self, io: &Io) -> &mut Sd {
        self.sd.get_or_insert_with(|| Box::new(io.sd.clone()))
    }

    fn load(&mut self, io: &Io, address: u32, size: u32) -> Option<u32> {
        if Sd::owns(address) {
            return Sd::settings(address).then(|| self.sd(io).read(address, size));
        }
        if address >> 8 == 0x4000_40 {
            return Some(self.qspi(io).read(address & 0xff, size));
        }
        let v = self.word(io, address & !3)?;
        Some((v >> (8 * (address & 3))) & mask(size))
    }

    fn word(&mut self, io: &Io, a: u32) -> Option<u32> {
        if let Some((n, off)) = serial::channel_at(a) {
            let s = self.serial.entry(n).or_insert_with(|| io.serial[n].clone());
            if n == io::LCD_CHANNEL
                && let Some(now) = self.lcd_cycle
            {
                s.poll(now);
            }
            return Some(s.read(off));
        }
        Some(match a {
            _ if register(a) => self
                .registers
                .get(&a)
                .copied()
                .unwrap_or_else(|| io.stored(a)),
            0x4002_621c => !io.keys_low,
            0x4002_620c => io::POWER_SWITCH_ON,
            0x4003_c000 => io.stored(a),
            0x4003_c018 if io.cpu_hz != 0 => {
                (io.now as u128 * 5_625_000 / io.cpu_hz as u128) as u32
            }
            0x4010_b000 => io.now as u32,
            0x4010_5080 => !self.crc.unwrap_or(io.crc),
            0x4002_6030 => io.cpu_hz as u32,
            DMA0..0x4000_1100 => self
                .card_dma
                .as_deref()
                .unwrap_or(&io.dma[0])
                .read(a - DMA0),
            NOR_ADDRESS => self.nor_addr.unwrap_or_else(|| io.nor.read(0xe0)),
            0x4110_00e4 => io.nor.read(0xe4),
            NOR_DATA => self.nor_data.unwrap_or_else(|| io.nor.read(0xe8)),
            tempo::BASE..0x4002_50a0 => self
                .tempo
                .as_ref()
                .unwrap_or(&io.tempo)
                .read(a - tempo::BASE),
            0x4003_1000..0x4003_2000 => {
                let dma = self.dma.as_ref().unwrap_or(&io.pl080);
                if dma.start != 0 {
                    return None;
                }
                dma.read(a & 0xfff)
            }
            dsp::BASE..dsp::END => self.dsp.read(&io.dsp, io.now, a)?,
            _ => return None,
        })
    }

    fn store(&mut self, io: &Io, a: u32, size: u32, value: u32) -> bool {
        let word = a & !3;
        if Sd::owns(a) {
            if Sd::settings(a) && (a & 3) + size <= 4 {
                self.sd(io).write(a, size, value, io.now);
                return true;
            }
            return false;
        }
        if a >> 8 == 0x4000_40 && (a & 3) + size <= 4 {
            self.qspi(io).write(a & 0xff, size, value);
            return true;
        }
        match a {
            // The checksum unit. Reads before
            // the first reset or feed must use the caller's live state.
            0x4010_5084 if size == 4 => {
                self.crc = Some(!0);
                return true;
            }
            0x4010_5000 if matches!(size, 1 | 2 | 4) => {
                self.crc = Some(io::feed_crc(self.crc.unwrap_or(io.crc), size, value));
                return true;
            }
            // Only the address and read strobe. The NOR command port at +e4,
            // including all writes to sample storage, remains unsupported.
            NOR_ADDRESS => {
                self.nor_addr = Some(value);
                return true;
            }
            NOR_DATA => {
                let at = self.nor_addr.unwrap_or_else(|| io.nor.read(0xe0));
                self.nor_data = Some(u32::from(io.nor.read_at(at)));
                return true;
            }
            _ => {}
        }
        if let Some((n, off)) = serial::channel_at(a) {
            let mut now = io.now;
            if n == io::LCD_CHANNEL {
                if off == 8 {
                    // A frozen transmitter can never become empty. Reject
                    // the default probe before the wait, as for a real IRQ.
                    if self.lcd_cycle.is_none() {
                        return false;
                    }
                    let data = self.word(io, PANEL).unwrap() & (1 << 29) != 0;
                    let lcd = self.lcd.get_or_insert_with(|| Box::new(io.lcd.clone()));
                    if data {
                        lcd.data(value as u8);
                    } else {
                        lcd.command(value as u8);
                    }
                }
                if let Some(t) = self.lcd_cycle {
                    self.serial
                        .entry(n)
                        .or_insert_with(|| io.serial[n].clone())
                        .poll(t);
                    now = t;
                }
            }
            self.serial
                .entry(n)
                .or_insert_with(|| io.serial[n].clone())
                .write(off, value, now);
            return true;
        }
        if size == 4 && a == word {
            match a {
                tempo::BASE..0x4002_50a0 => {
                    self.tempo.get_or_insert_with(|| io.tempo.clone()).write(
                        a - tempo::BASE,
                        value,
                        io.now,
                    );
                    return true;
                }
                0x4003_1000..0x4003_2000 => {
                    // Compare the submitted descriptor and command only. A
                    // transfer needs the scheduler and is never performed here.
                    let dma = self.dma.get_or_insert_with(|| io.pl080.clone());
                    if dma.start != 0 {
                        return false;
                    }
                    dma.write(a & 0xfff, value);
                    return true;
                }
                DMA0..0x4000_1100 => {
                    // Setting up DMA0 is private. A transfer
                    // would change RAM outside this private register file.
                    let dma = self
                        .card_dma
                        .get_or_insert_with(|| Box::new(io.dma[0].clone()));
                    return dma.write(a - DMA0, value).is_none();
                }
                dsp::BASE..dsp::END => return self.dsp.write(&io.dsp, io.now, a, value),
                _ => {}
            }
        }
        if !register(word) || (a & 3) + size > 4 {
            return false;
        }
        let old = self.word(io, word).unwrap();
        let shift = 8 * (a & 3);
        let new = (old & !(mask(size) << shift)) | ((value & mask(size)) << shift);
        if word == PANEL && (old ^ new) & (1 << 25) != 0 {
            // Reset is toggled before waiting for the panel. Only
            // model the edge here. The greeting needs a scheduled replay.
            let panel = self.panel.get_or_insert_with(|| Box::new(io.panel.clone()));
            panel.reset(new & (1 << 25) == 0, io.now);
        }
        self.registers.insert(word, new);
        true
    }
}

/// These words in the panel path use Io::stored and Io::store on the
/// live board. Compare every access in order. No device behavior is
/// inferred for the emulator's otherwise unmodeled register file.
fn register(a: u32) -> bool {
    matches!(
        a,
        PANEL | 0x4002_6208
        // The SD controller below 40005240 has its own copy, see `sd`.
        | 0x4000_5240..=0x4000_52fc
        // Pin and clock registers. The plain storage fallback in Io handles
        // this pin bank. 40026218 also resets the private panel state.
        | 0x4001_0000..=0x4001_00fc | 0x4002_6228
        | 0x4002_6000..=0x4002_6008 | 0x4002_6010 | 0x4005_5050..=0x4005_5064
        | 0x4002_6248 | 0x4002_6260 | 0x4002_6264 | 0x4002_6d30
        | 0x4002_6400
            ..0x4002_6a40 | 0x4005_4000 | 0x4005_4004 | 0x4005_4028
        | 0x4002_9504
        | 0x4005_90c0 | 0x4005_90c4 | 0x4005_90d4 // timer 3
    )
}

impl Journal {
    pub(crate) fn read(&mut self, io: &Io, address: u32, size: u32) -> u32 {
        if (address & 3) + size <= 4
            && let Some(result) = self.devices.load(io, address, size)
        {
            self.devices
                .trace
                .push(DeviceAccess::Read(address, size, result));
            return result;
        }
        self.blocked.get_or_insert(Error::Peripheral {
            address,
            size,
            write: false,
        });
        0
    }

    pub(crate) fn write(&mut self, io: &Io, address: u32, size: u32, value: u32) {
        if self.devices.store(io, address, size, value) {
            self.devices
                .trace
                .push(DeviceAccess::Write(address, size, value));
        } else {
            self.blocked.get_or_insert(Error::Peripheral {
                address,
                size,
                write: true,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcd_selector_and_command_and_data_are_all_private() {
        let io = Io::new();
        let mut probe = Devices::default();
        let tx = serial::base(io::LCD_CHANNEL) + 8;
        probe.lcd_cycle = Some(12);
        assert!(probe.store(&io, tx, 4, 0xc1));
        assert!(probe.store(&io, PANEL, 4, 1 << 29));
        probe.lcd_cycle = Some(500);
        assert!(probe.store(&io, tx, 1, b'X' as u32));
        let lcd = probe.lcd.unwrap();
        assert_eq!(lcd.row(1)[1], b'X');
        assert_eq!((lcd.commands, lcd.writes), (1, 1));
        assert_eq!(io.lcd.row(1)[1], b' ');
        assert_eq!(
            (io.lcd.commands, io.lcd.writes, io.stored(PANEL)),
            (0, 0, 0)
        );
    }

    #[test]
    fn hs_spi_reads_preserve_the_live_fifo_including_subword_accesses() {
        let mut io = Io::new();
        let mut probe = Devices::default();
        let base = 0x4000_4000;
        // Queue four input bytes in a live transaction. A byte access must
        // pop exactly one entry, even at a nonzero offset within the word.
        io.qspi.write(0x38, 1, 1);
        for b in [0x9f, 0, 0, 0] {
            io.qspi.write(0x50, 1, b);
        }
        assert_eq!(probe.load(&io, base + 0x91, 1), Some(0xff));
        assert_eq!(probe.load(&io, base + 0x40, 4), Some(0x301));
        assert_eq!(probe.load(&io, base + 0x90, 4), Some(0x18_20_c2));
        assert!(probe.store(&io, base, 1, 1));
        assert_eq!(probe.load(&io, base, 1), Some(0x11));
        assert_eq!(io.qspi.read(0, 1), 0);
        assert_eq!(io.qspi.read(0x40, 4), 0x401);
        assert_eq!(io.qspi.read(0x90, 4), 0x1820_c2ff);
        assert!(io.qspi.flash.dirty.is_empty());
    }

    #[test]
    fn sample_store_address_and_read_strobe_are_local_but_commands_are_rejected() {
        let mut io = Io::new();
        let mut probe = Devices::default();
        let base = io::nor::BASE;
        io.nor.data = vec![1, 2, 3, 4];
        io.nor.write(0xe0, base);
        io.nor.write(0xe8, 0);
        assert_eq!(probe.load(&io, NOR_DATA, 2), Some(0x0201));
        for (at, data) in [(base + 3, 0x0403), (base + 4, 0xffff), (base - 1, 0xffff)] {
            assert!(probe.store(&io, NOR_ADDRESS, 4, at));
            assert_eq!(probe.load(&io, NOR_ADDRESS, 4), Some(at));
            assert!(probe.store(&io, NOR_DATA, 4, 0));
            assert_eq!(probe.load(&io, NOR_DATA, 4), Some(data));
        }
        assert!(!probe.store(&io, NOR_ADDRESS + 4, 4, 0));
        assert_eq!(io.nor.read(0xe0), base);
        assert_eq!(io.nor.read(0xe8), 0x0201);
        assert_eq!(
            (io.nor.reads, io.nor.unknown_reads, io.nor.programmed),
            (1, 0, 0)
        );
    }

    #[test]
    fn record_checksums_follow_the_live_bus_widths_without_changing_its_accumulator() {
        let mut io = Io::new();
        let mut reference = Io::new();
        let mut bus = crate::bus::Bus::new();
        let mut probe = Devices::default();
        let data = 0x4010_5000;
        let read = data + 0x80;
        let reset = data + 0x84;
        io.crc = 0x1234_abcd;
        reference.crc = io.crc;
        assert_eq!(probe.load(&io, read, 4), Some(!io.crc));
        for (address, width, value) in [
            (data, 1, 0x78),
            (reset, 4, 1),
            (data, 4, 0x3433_3231),
            (data, 2, 0x3635),
            (data, 1, 0x37),
            (data, 2, 0x3938),
        ] {
            assert!(probe.store(&io, address, width, value));
            reference.write(&mut bus, address, width, value);
            for (offset, size) in [(0, 4), (2, 2), (1, 1)] {
                assert_eq!(
                    probe.load(&io, read + offset, size),
                    Some(reference.read(&mut bus, read + offset, size))
                );
            }
        }
        // Standard CRC-32 test vector "123456789".
        assert_eq!(probe.load(&io, read, 4), Some(0xcbf4_3926));
        assert!(!probe.store(&io, data + 1, 1, 0));
        assert!(!probe.store(&io, reset, 2, 1));
        assert_eq!(io.crc, 0x1234_abcd);
    }

    #[test]
    fn sd_settings_match_the_live_controller_and_leave_it_and_the_card_alone() {
        let blank = || crate::card::Card::blank(8 << 20).unwrap().share();
        let (mut io, mut live) = (Io::new(), Io::new());
        let mut bus = crate::bus::Bus::new();
        io.sd.insert(Some(blank()));
        live.sd.insert(Some(blank()));
        let mut probe = Devices::default();
        // Clock, option, reset, bus width, event flags and masks.
        for (a, v) in [(0x48, 0x120), (0x50, 0x40e0), (0x1c0, 1), (0x200, 7), (0x38, 0), (0x40, 0x31d), (4, 2)] {
            let a = 0x4000_5000 + a;
            let before = io.sd.read(a, 4);
            assert!(probe.store(&io, a, 4, v));
            live.write(&mut bus, a, 4, v);
            assert_eq!(probe.load(&io, a, 4), Some(live.read(&mut bus, a, 4)), "{a:08x}");
            assert_eq!(io.sd.read(a, 4), before, "{a:08x}");
        }
        // Commands and data would reach the card that the copy shares.
        for a in [0x4000_5000, 0x4000_5060, 0x4000_3000] {
            assert!(!probe.store(&io, a, 4, 0x18));
            assert_eq!(probe.load(&io, a, 4), None);
        }
        assert_eq!(io.sd.commands, 0);
    }

    #[test]
    fn pin_overlays_keep_the_live_reset_line_and_unwritten_bytes() {
        let mut io = Io::new();
        let mut probe = Devices::default();
        let mut bus = crate::bus::Bus::new();
        for address in [
            0x4001_0000,
            0x4001_00b4,
            0x4001_00a0,
            0x4000_5280,
            0x4005_4000,
            0x4005_4004,
            0x4002_6000,
            0x4002_6008,
            0x4002_6010,
            0x4005_5054,
            0x4005_5064,
            0x4002_6248,
            0x4002_6260,
            0x4002_6264,
            0x4002_6d30,
            0x4002_9504,
            0x4005_90c4,
            0x4005_90d4,
        ] {
            io.write(&mut bus, address, 4, 0x0403_0201);
            assert_eq!(
                probe.load(&io, address, 4),
                Some(io.read(&mut bus, address, 4))
            );
            assert!(probe.store(&io, address + 1, 1, 0x33));
            assert_eq!(probe.load(&io, address, 4), Some(0x0403_3301));
            assert_eq!(io.stored(address), 0x0403_0201);
        }
        let idle = io.panel.next_event();
        assert!(probe.store(&io, PANEL + 3, 1, 2));
        assert_ne!(probe.panel.as_ref().unwrap().next_event(), idle);
        assert_eq!(probe.load(&io, PANEL, 4), Some(1 << 25));
        assert!(probe.store(&io, PANEL + 3, 1, 0));
        assert_eq!(probe.panel.as_ref().unwrap().next_event(), idle);
        assert_eq!(io.panel.next_event(), idle);
        assert_eq!(io.stored(PANEL), 0);
    }
}
