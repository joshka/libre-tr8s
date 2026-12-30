//! Observe actual bus traffic in an address range, including DMA transfers.
//! Host inspection through Bus::slice and isolated invocations are excluded.
use std::ops::Range;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Access {
    Read,
    Write,
    Fetch,
}

/// The most recent CPU coordinates are context for DMA, not its owner.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Touch {
    pub core: usize,
    pub pc: u32,
    pub address: u32,
    pub size: u32,
    pub access: Access,
}

#[derive(Debug)]
pub struct Watch {
    region: Range<u32>,
    log: Option<Vec<Touch>>,
    log_region: Option<Range<u32>>,
    writes_of_interest: Vec<Range<u32>>,
    pages: u64,
    modified: bool,
    pub reads: u64,
    pub writes: u64,
    pub fetches: u64,
    pub first: Option<Touch>,
    /// The minimum start and maximum end, which may enclose untouched holes.
    pub bounds: Option<Range<u32>>,
    /// First access associated with the other core or code outside the region.
    pub outside: Option<Touch>,
}

impl Watch {
    pub fn new(region: Range<u32>) -> Self {
        assert!(!region.is_empty());
        Self {
            region,
            log: None,
            log_region: None,
            writes_of_interest: Vec::new(),
            pages: 0,
            modified: false,
            reads: 0,
            writes: 0,
            fetches: 0,
            first: None,
            bounds: None,
            outside: None,
        }
    }

    /// Record individual reads and writes between trace callbacks instead
    /// of maintaining range counts. The host drains after each instruction.
    /// Accesses performed on a cloned core are still excluded.
    pub fn data_log() -> Self {
        Self {
            log: Some(Vec::with_capacity(16)),
            ..Self::new(0..u32::MAX)
        }
    }

    /// Collect data traffic for a second window without losing the primary
    /// audit. Unlike data_log(), this mode keeps the original region counters.
    pub fn record_data(&mut self, region: Range<u32>) {
        assert!(!region.is_empty() && self.log.is_none());
        self.log_region = Some(region);
        self.log = Some(Vec::new());
    }

    pub fn drain(&mut self) -> impl Iterator<Item = Touch> + '_ {
        self.log.iter_mut().flat_map(|v| v.drain(..))
    }

    pub fn data_pending(&self) -> bool {
        self.log.as_ref().is_some_and(|v| !v.is_empty())
    }

    /// A separate write notification for small observation windows. The
    /// page bitmap is only a prefilter. It never decides whether a write hit.
    pub fn track_writes(&mut self, ranges: Vec<Range<u32>>) {
        self.pages = 0;
        for range in &ranges {
            assert!(!range.is_empty());
            for page in range.start >> 12..=(range.end - 1) >> 12 {
                self.pages |= 1 << (page & 63);
            }
        }
        self.writes_of_interest = ranges;
    }

    /// Drain between instructions so a change followed by a restore in
    /// the same millisecond is still visible.
    #[inline]
    pub fn take_modified(&mut self) -> bool {
        std::mem::take(&mut self.modified)
    }

    #[inline(always)]
    pub(crate) fn observe(&mut self, who: (usize, u32), address: u32, size: u32, access: Access) {
        if access == Access::Write && self.pages != 0 {
            let end = address.saturating_add(size - 1);
            let mask = (1 << (address >> 12 & 63)) | (1 << (end >> 12 & 63));
            if mask & self.pages != 0
                && self
                    .writes_of_interest
                    .iter()
                    .any(|r| address < r.end && end >= r.start)
            {
                self.modified = true;
            }
        }
        if let Some(log) = &mut self.log {
            if access != Access::Fetch
                && self
                    .log_region
                    .as_ref()
                    .is_none_or(|r| address < r.end && address.saturating_add(size - 1) >= r.start)
            {
                log.push(Touch {
                    core: who.0,
                    pc: who.1,
                    address,
                    size,
                    access,
                });
            }
            if self.log_region.is_none() {
                return;
            }
        }
        if address < self.region.end && address.saturating_add(size - 1) >= self.region.start {
            self.hit(who, address, size, access);
        }
    }

    #[cold]
    #[inline(never)]
    fn hit(&mut self, (core, pc): (usize, u32), address: u32, size: u32, access: Access) {
        match access {
            Access::Read => self.reads += 1,
            Access::Write => self.writes += 1,
            Access::Fetch => self.fetches += 1,
        }
        let touch = Touch {
            core,
            pc,
            address,
            size,
            access,
        };
        self.first.get_or_insert(touch);
        let end = address.saturating_add(size);
        let bounds = self.bounds.get_or_insert(address..end);
        bounds.start = bounds.start.min(address);
        bounds.end = bounds.end.max(end);
        if core != 0 || !self.region.contains(&pc) {
            self.outside.get_or_insert(touch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_traffic_preserves_the_audit_and_keeps_crossing_transfers() {
        let mut w = Watch::new(0x100..0x200);
        w.record_data(0x180..0x300);
        for (a, kind) in [
            (0x100, Access::Read),
            (0x17c, Access::Read),
            (0x17d, Access::Write),
            (0x180, Access::Fetch),
            (0x2ff, Access::Read),
            (0x300, Access::Write),
        ] {
            w.observe((1, 0x40), a, 4, kind);
        }
        assert_eq!((w.reads, w.writes, w.fetches), (2, 1, 1));
        assert_eq!(
            w.drain().map(|t| t.address).collect::<Vec<_>>(),
            [0x17d, 0x2ff]
        );
        assert!(w.drain().next().is_none());
    }

    #[test]
    fn crossing_writes_and_hash_collisions_do_not_change_audit_counts() {
        let mut w = Watch::new(0x100..0x200);
        w.track_writes(vec![0x4000..0x4004, 0x1fffc..0x20001]);
        for (a, n, expected) in [
            (0x3ffc, 4, false),
            (0x3ffd, 4, true),
            (0x4003, 1, true),
            (0x4004, 1, false),
            (0x44000, 1, false),
            (0x20000, 1, true),
            (0x100, 1, false),
        ] {
            w.observe((0, 0), a, n, Access::Read);
            assert!(!w.take_modified());
            w.observe((0, 0), a, n, Access::Write);
            assert_eq!(w.take_modified(), expected);
            assert!(!w.take_modified());
        }
        assert_eq!((w.reads, w.writes), (1, 1));
    }
}
