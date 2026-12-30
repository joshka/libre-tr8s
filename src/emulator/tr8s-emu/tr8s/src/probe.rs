//! Replay one call on a clone of the current core, then undo its RAM writes.
//!
//! Called from [`Machine::run_traced`](crate::machine::Machine::run_traced) at a
//! known function entry. The other core, device clocks and interrupt delivery are
//! frozen. The caller supplies the original register state, including LR and SP.
//! Known device accesses are recorded against a frozen snapshot, others stop
//! the probe before they can change live I/O. No full machine
//! image or saved flash needs to be copied out of the emulator.

use crate::bus::Bus;
use crate::cpu::{Cpu, Stop};
use crate::decode::Op;
use std::collections::BTreeMap;
use std::fmt;

mod devices;
mod image;
mod watch;
pub use devices::DeviceAccess;
pub(crate) use image::Image;
pub use image::{IMAGE_LIMIT, NEAR_BASE, REPLAY_BASE};
pub use watch::{Access, Touch, Watch};

/// Access to the core's own system registers, performed on the CPU clone.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SystemAccess {
    /// Address, width in bytes and returned word before narrowing.
    Read(u32, u32, u32),
    /// Address, width in bytes and value.
    Write(u32, u32, u32),
}

/// Why the isolated invocation cannot be compared.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Error {
    InvalidEntry(u32),
    InvalidReturn(u32),
    InvalidStack(u32),
    CrossesRegion(u32),
    Peripheral {
        address: u32,
        size: u32,
        write: bool,
    },
    Stopped(Stop),
    NeedsScheduler(u32),
    Limit(u32),
    Nested,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEntry(a) => write!(f, "invalid call entry {a:#010x}"),
            Self::InvalidReturn(a) => write!(f, "invalid return address {a:#010x}"),
            Self::InvalidStack(a) => write!(f, "unexpected stack pointer {a:#010x}"),
            Self::CrossesRegion(a) => write!(f, "RAM access straddles a region at {a:#010x}"),
            Self::Peripheral {
                address,
                size,
                write,
            } => {
                let op = if *write { "write" } else { "read" };
                write!(f, "{size}-byte device {op} at {address:#010x}")
            }
            Self::Stopped(reason) => write!(f, "core stopped at {reason:#x?}"),
            Self::NeedsScheduler(a) => write!(f, "requires scheduling at {a:#010x}"),
            Self::Limit(a) => write!(f, "instruction limit at {a:#010x}"),
            Self::Nested => f.write_str("another probe owns the bus"),
        }
    }
}

impl std::error::Error for Error {}

/// What a caller knows of the program under test and its scheduler, which the emulator doesn't. Put it in
/// [`Bus::guide`]. Without one, a handler has to return through the frame it was entered with, and only waits that
/// can be told from their instructions are noticed.
#[derive(Clone, Copy)]
pub struct Guide {
    /// Whether the call can't go on from here unless the scheduler runs. Asked before each instruction. The last
    /// argument is for its own use: it starts as `None` for each call and is kept until the call ends.
    pub waits: fn(&Bus, &Cpu, &mut Option<u32>) -> bool,
    /// Whether a handler may return with another EXC_RETURN than it was entered with, because it switched tasks.
    /// Gets the core as it was at entry and as it is after the return, the EXC_RETURN, and PSP before it.
    pub switched: fn(&Bus, &Cpu, &Cpu, u32, u32) -> bool,
}

/// Effects visible outside one call. RAM bytes are reported by absolute address.
/// Stack arguments at or above the entry SP are included. Only writes to storage
/// allocated by the call itself are private.
pub struct Outcome {
    pub cpu: Cpu,
    /// EXC_RETURN actually consumed on the clone, including the chosen FP frame.
    pub exception_return: Option<u32>,
    pub changes: BTreeMap<u32, u8>,
    pub system: Vec<SystemAccess>,
    pub devices: Vec<DeviceAccess>,
    pub exclusives: [Option<u32>; 2],
    pub sev: bool,
    pub stack_bytes: u32,
    pub instructions: u32,
    /// Branch-with-link destinations, including subcalls. Diagnostic only.
    pub calls: Vec<u32>,
    /// Original entry PCs remapped to the staged image during nested calls.
    pub redirected: Vec<u32>,
}

/// Record the actual width for unaligned and overlapping stores. Replay in
/// reverse order so the first store at a byte always wins during rollback.
struct Undo {
    address: u32,
    size: u8,
    old: [u8; 4],
    frame: u32,
}

#[derive(Default)]
pub(crate) struct Journal {
    pub(crate) candidate: bool,
    // EXC_RETURN, MSP and PSP before consuming the hardware frame.
    pub(crate) unstack: Option<(u32, u32, u32)>,
    devices: devices::Devices,
    stores: Vec<Undo>,
    blocked: Option<Error>,
}

impl Journal {
    pub(crate) fn fits(&mut self, address: u32, len: u32) -> bool {
        if (address & 0xffff) + len <= 65536
            || crate::bus::RAM
                .iter()
                .any(|&(_, base, size)| address.wrapping_sub(base) <= size - len)
        {
            return true;
        }
        self.blocked.get_or_insert(Error::CrossesRegion(address));
        false
    }

    pub(crate) fn save(&mut self, address: u32, bytes: &[u8]) -> bool {
        if !self.fits(address, bytes.len() as u32) {
            return false;
        }
        let mut old = [0; 4];
        old[..bytes.len()].copy_from_slice(bytes);
        self.stores.push(Undo {
            address,
            size: bytes.len() as u8,
            old,
            frame: u32::MAX,
        });
        true
    }

    fn changes(&self, bus: &Bus, entry_sp: u32) -> BTreeMap<u32, u8> {
        let mut initial = BTreeMap::new();
        for store in &self.stores {
            for i in 0..store.size {
                let address = store.address + u32::from(i);
                let visible = !(store.frame..entry_sp).contains(&address);
                let byte = initial
                    .entry(address)
                    .or_insert((store.old[usize::from(i)], false));
                byte.1 |= visible;
            }
        }
        initial
            .into_iter()
            .filter_map(|(address, (old, visible))| {
                if !visible {
                    return None;
                }
                let byte = bus.slice(address, 1)[0];
                (byte != old).then_some((address, byte))
            })
            .collect()
    }
}

/// The only operations on the live machine during a probe are reversible stores
/// through the bus. Restoring through it also invalidates decoded instructions.
struct Session<'a> {
    bus: &'a mut Bus,
    watch: Option<Box<Watch>>,
    exclusives: [Option<u32>; 2],
    sev: bool,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        let bus = &mut self.bus;
        if let Some(journal) = bus.probe.take() {
            for w in journal.stores.into_iter().rev() {
                let value = u32::from_le_bytes(w.old);
                match w.size {
                    1 => bus.write8(w.address, value as u8),
                    2 => bus.write16(w.address, value as u16),
                    _ => bus.write32(w.address, value),
                }
            }
        }
        bus.sev = self.sev;
        bus.exclusive = self.exclusives;
        bus.watch = self.watch.take();
    }
}

/// Invoke the function at an even Thumb instruction address without committing
/// its effects. Returns an [`Error`] for an unsuitable frame, device access,
/// blocked core, unsupported instruction or failure to return within `limit`.
pub fn call(bus: &mut Bus, input: &Cpu, entry: u32, limit: u32) -> Result<Outcome, Error> {
    invoke(bus, input, entry, limit, None, false)
}

/// Replay a compiled caller together with a set of compiled callees. Firmware
/// function pointers retain their original values. At a mapped entry the PC
/// changes, preserving the real caller's LR, stack, registers and interrupt
/// state. This includes indirect calls and tail branches. No live CPU is
/// redirected and an original-only replay never sees the staged image.
pub fn call_linked(
    bus: &mut Bus,
    input: &Cpu,
    entry: u32,
    limit: u32,
    links: &BTreeMap<u32, u32>,
) -> Result<Outcome, Error> {
    invoke(bus, input, entry, limit, Some(links), false)
}

/// Diagnostic for synchronous LCD polling. Only a *private copy* of the
/// LCD serial channel advances by guest instruction count. Other devices,
/// the other CPU and interrupts remain frozen. A pass provides evidence
/// about this completion model only. Use scheduled playback for timing.
pub fn call_with_lcd_clock(
    bus: &mut Bus,
    input: &Cpu,
    entry: u32,
    limit: u32,
    links: Option<&BTreeMap<u32, u32>>,
) -> Result<Outcome, Error> {
    invoke(bus, input, entry, limit, links, true)
}

/// After a taken branch, recognize LDR / TST / BEQ and LDR / CMP / BLO over a
/// stable aligned RAM word. It cannot exit in this probe. The other core
/// and interrupt delivery are frozen, so only the scheduled run can
/// supply a new value.
///
/// No instruction is elided in a successful call. A counter, an updating
/// load, a device access, or a linked replacement must run normally.
fn waiting_for_ram(bus: &mut Bus, cpu: &Cpu, links: Option<&BTreeMap<u32, u32>>, cond: u8) -> bool {
    let pc = cpu.pc;
    if cpu.it != 0
        || pc & 0xffff > 0xfffa
        || !bus.is_ram(pc)
        || links.is_some_and(|map| (0..=2).any(|i| map.contains_key(&(pc + i * 2))))
    {
        return false;
    }
    let load = bus.fetch(pc);
    let test = bus.fetch(pc + 2);
    if load.op != Op::LdrI
        || load.len != 2
        || load.s != crate::decode::PRE
        || load.rd == load.rn
        || test.len != 2
        || test.rd != crate::decode::SINK
        || test.rn != load.rd
    {
        return false;
    }
    let a = cpu.r[load.rn as usize].wrapping_add(load.imm);
    if a & 3 != 0 || !bus.is_ram(a) {
        return false;
    }
    let value = bus.peek32(a);
    let other = cpu.r[test.rm as usize];
    cpu.r[load.rd as usize] == value
        && match (test.op, cond) {
            (Op::AndR, 0) => value & other == 0,
            (Op::SubR, 3) => value < other,
            _ => false,
        }
}

fn invoke(
    bus: &mut Bus,
    input: &Cpu,
    entry: u32,
    limit: u32,
    links: Option<&BTreeMap<u32, u32>>,
    lcd_clock: bool,
) -> Result<Outcome, Error> {
    let lr = input.r[14];
    let sp = input.r[13];
    let candidate = bus
        .replay
        .as_ref()
        .is_some_and(|image| image.contains(entry));
    if entry & 1 != 0
        || !(bus.is_ram(entry) || candidate)
        || input.it != 0
        || (links.is_some() && !candidate)
    {
        return Err(Error::InvalidEntry(entry));
    }
    let handler = input.ipsr != 0
        && matches!(
            lr,
            0xffff_ffe1 | 0xffff_ffe9 | 0xffff_ffed | 0xffff_fff1 | 0xffff_fff9 | 0xffff_fffd
        );
    if !handler && (lr & 1 == 0 || !bus.is_ram(lr & !1) || lr & !1 == entry) {
        return Err(Error::InvalidReturn(lr));
    }
    if sp & 3 != 0 || !bus.is_ram(sp.wrapping_sub(1)) {
        return Err(Error::InvalidStack(sp));
    }
    if bus.probe.is_some() {
        return Err(Error::Nested);
    }
    let mut cpu = input.clone();
    cpu.private_log = Some(Vec::new());
    cpu.pc = entry;
    let mut low = sp;
    let mut calls = Vec::new();
    let mut redirected = Vec::new();
    bus.probe = Some(Journal {
        candidate,
        ..Journal::default()
    });
    let mut session = Session {
        watch: bus.watch.take(),
        exclusives: bus.exclusive,
        sev: bus.sev,
        bus,
    };
    let bus = &mut session.bus;
    let guide = bus.guide;
    let mut kept = None;
    for count in 1..=limit {
        if guide.is_some_and(|g| (g.waits)(bus, &cpu, &mut kept)) {
            return Err(Error::NeedsScheduler(cpu.pc));
        }
        if let Some(links) = links
            && !bus
                .replay
                .as_ref()
                .is_some_and(|image| image.contains(cpu.pc))
            && let Some(&destination) = links.get(&cpu.pc)
        {
            if cpu.it != 0 || !bus.is_ram(cpu.pc) {
                return Err(Error::InvalidEntry(cpu.pc));
            }
            if destination & 1 != 0
                || !bus
                    .replay
                    .as_ref()
                    .is_some_and(|image| image.contains(destination))
            {
                return Err(Error::InvalidEntry(destination));
            }
            redirected.push(cpu.pc);
            cpu.pc = destination;
        }
        let pc = cpu.pc;
        let instruction = bus.fetch(pc);
        let runs = cpu.it == 0 || cpu.cond(cpu.it >> 4);
        if runs && matches!(instruction.op, Op::Svc | Op::Wfi | Op::Wfe) {
            return Err(Error::NeedsScheduler(pc));
        }
        let top = cpu.r[13];
        let journal = bus.probe.as_mut().unwrap();
        if lcd_clock {
            journal.devices.lcd_cycle = Some(cpu.cycles);
        }
        let before = journal.stores.len();
        cpu.step(bus);
        let journal = bus.probe.as_mut().unwrap();
        if let Some(reason) = journal.blocked.take() {
            return Err(reason);
        }
        if let Some(reason) = cpu.stop {
            return Err(Error::Stopped(reason));
        }
        if runs
            && instruction.op == Op::Bcond
            && matches!(instruction.ra, 0 | 3)
            && instruction.len == 2
            && cpu.pc == pc.wrapping_sub(4)
            && waiting_for_ram(bus, &cpu, links, instruction.ra)
        {
            return Err(Error::NeedsScheduler(cpu.pc));
        }
        if runs && matches!(instruction.op, Op::Bl | Op::Blx) {
            calls.push(cpu.pc);
        }
        let current = if let Some((ret, restored_sp, psp)) = bus.probe.as_ref().unwrap().unstack {
            if !handler
                || !bus.is_ram(cpu.pc)
                || (ret != lr && !guide.is_some_and(|g| (g.switched)(bus, input, &cpu, ret, psp)))
            {
                return Err(Error::InvalidReturn(ret));
            }
            restored_sp
        } else {
            cpu.r[13]
        };
        if current & 3 != 0
            || current > sp
            || sp - current > 65536
            || !bus.is_ram(current.wrapping_sub(1))
        {
            return Err(Error::InvalidStack(current));
        }
        low = low.min(current);
        for store in &mut bus.probe.as_mut().unwrap().stores[before..] {
            store.frame = top.min(current);
        }
        let exception_return = bus.probe.as_ref().unwrap().unstack.map(|(ret, _, _)| ret);
        if exception_return.is_some() || (!handler && cpu.pc == lr & !1) {
            if current != sp {
                return Err(Error::InvalidStack(current));
            }
            let changes = bus.probe.as_ref().unwrap().changes(bus, sp);
            return Ok(Outcome {
                exception_return,
                system: cpu.private_log.take().unwrap(),
                devices: std::mem::take(&mut bus.probe.as_mut().unwrap().devices.trace),
                cpu,
                changes,
                calls,
                redirected,
                exclusives: bus.exclusive,
                sev: bus.sev,
                stack_bytes: sp - low,
                instructions: count,
            });
        }
    }
    Err(Error::Limit(cpu.pc))
}

#[cfg(test)]
mod tests;
