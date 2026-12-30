//! A read-only code window for isolated replay and opt-in integration runs.
//! Stock RAM and the live board's address map stay unchanged.
use crate::bus::Bus;
use crate::decode::{self, Insn, Op};

/// Outside every device and RAM range on the simulated board.
pub const REPLAY_BASE: u32 = 0x7000_0000;
/// The same, within reach of a direct BL from the start of SDRAM. Does not overlap `LAB_PAGE`.
pub const NEAR_BASE: u32 = 0x5fe0_0000;
pub const IMAGE_LIMIT: usize = 1 << 20;

pub(crate) struct Image {
    base: u32,
    bytes: Vec<u8>,
    cache: Vec<Insn>,
    pub(crate) running: bool,
    pub(crate) invalid: Option<u32>,
}

impl Bus {
    /// Stage replacement code. A live CPU cannot access this mapping until
    /// the host explicitly requests an integrated run.
    pub fn stage_replay(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.stage_replay_at(REPLAY_BASE, bytes)
    }

    /// Choose exactly one non-RAM mapping. The near option lets the linker
    /// reach the SDRAM application without extra r12-clobbering thunks.
    pub fn stage_replay_at(&mut self, base: u32, bytes: &[u8]) -> Result<(), &'static str> {
        if !matches!(base, REPLAY_BASE | NEAR_BASE) {
            return Err("unsupported replay address");
        }
        if bytes.is_empty() || bytes.len() > IMAGE_LIMIT || self.probe.is_some() {
            return Err("empty or oversized replay image, or replay in progress");
        }
        self.replay = Some(Image {
            base,
            bytes: bytes.to_vec(),
            cache: vec![Insn::default(); bytes.len() / 2],
            running: false,
            invalid: None,
        });
        Ok(())
    }

    /// Make staged replacements available to both simulated CPUs, including
    /// in interrupt handlers. The host must still select any redirected calls.
    pub fn enable_source(&mut self) -> Result<(), &'static str> {
        if self.probe.is_some() {
            return Err("replay already in progress");
        }
        self.replay.as_mut().ok_or("no staged code")?.running = true;
        Ok(())
    }

    /// First attempt to modify the read-only code window or read past the end.
    pub fn source_error(&self) -> Option<u32> {
        self.replay.as_ref().and_then(|image| image.invalid)
    }

    /// Resolve a relocation in the live decoder cache only. The rebuilt
    /// image lives far enough away to require a linker thunk. A matching
    /// direct BL in board RAM is evidence for one instruction and intact
    /// r12. Check that RAM on first use, after the startup copies.
    ///
    /// A different stock instruction leaves the thunk in place. A malformed
    /// source site, veneer or target means the relocation list is stale.
    pub fn resolve_source_bl(
        &mut self,
        source: u32,
        thunk: u32,
        original: u32,
        target: u32,
    ) -> Result<bool, &'static str> {
        if (source | thunk | original | target) & 1 != 0
            || !self.is_ram(original)
            || !self.is_ram(target)
            || self.probe.is_some()
        {
            return Err("invalid direct import addresses or replay in progress");
        }
        let raw = self.peek32(original);
        let stock = decode::decode(original, raw as u16, (raw >> 16) as u16);
        let image = self
            .replay
            .as_mut()
            .filter(|i| i.running)
            .ok_or("no active source")?;
        let call = image.fetch(source).ok_or("missing rebuilt call")?;
        if call.op != Op::Bl || call.len != 4 || call.imm != thunk {
            return Err("expected BL to a local linker thunk");
        }
        // Accept precisely MOVW ip, #lo / MOVT ip, #hi / BX ip.
        let lo = image.fetch(thunk).ok_or("missing MOVW")?;
        let hi = image.fetch(thunk + 4).ok_or("missing MOVT")?;
        if image.read(thunk, 2).unwrap_or(0) & 0xfbf0 != 0xf240
            || lo.op != Op::MovImm32
            || lo.rd != 12
            || lo.len != 4
            || hi.op != Op::Movt
            || hi.rd != 12
            || hi.len != 4
            || image.read(thunk + 8, 2) != Some(0x4760)
            || lo.imm | (hi.imm << 16) != target | 1
        {
            return Err("unexpected linker thunk or Thumb target");
        }
        if stock.op != Op::Bl || stock.len != 4 || stock.imm != target {
            return Ok(false);
        }
        image.cache[((source - image.base) / 2) as usize].imm = target;
        Ok(true)
    }
}

impl Image {
    pub(crate) fn mapped(&self, a: u32) -> bool {
        self.running && a.wrapping_sub(self.base) < IMAGE_LIMIT as u32
    }
    pub(super) fn contains(&self, address: u32) -> bool {
        address.wrapping_sub(self.base) < self.bytes.len() as u32
    }

    pub(crate) fn read(&self, address: u32, size: usize) -> Option<u32> {
        let index = address.checked_sub(self.base)? as usize;
        let mut raw = [0; 4];
        raw[..size].copy_from_slice(self.bytes.get(index..index + size)?);
        Some(u32::from_le_bytes(raw))
    }

    pub(crate) fn fetch(&mut self, pc: u32) -> Option<Insn> {
        let index = pc.checked_sub(self.base)? as usize;
        let cached = self.cache.get_mut(index >> 1)?;
        if cached.len == 0 {
            let a = u16::from_le_bytes(self.bytes.get(index..index + 2)?.try_into().ok()?);
            let b = if decode::is_wide(a) {
                u16::from_le_bytes(self.bytes.get(index + 2..index + 4)?.try_into().ok()?)
            } else {
                0
            };
            *cached = decode::decode(pc, a, b);
        }
        Some(*cached)
    }
}
