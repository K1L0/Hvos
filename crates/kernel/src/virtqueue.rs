//! Split virtqueue (legacy vring) walker with bounds-checked guest RAM access.
//!
//! All accesses go through checked slice indexing on the domain's RAM, so a
//! hostile guest can never make the walker touch memory outside `0..ram.len()`.

use crate::virtio::GuestRam;
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};
use virtio_defs::{VIRTQ_DESC_F_NEXT, VIRTQ_DESC_F_WRITE, VirtqUsedElem, used_ring_offset};

/// Default ring size of every queue.
pub const QUEUE_SIZE: u16 = 64;

/// One buffer segment of a descriptor chain: (guest-physical address, length, device-writable).
pub type Segment = (u64, u32, bool);

/// A popped descriptor chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescChain {
    /// Index of the head descriptor (reported back in the used ring).
    pub head: u16,
    pub segs: Vec<Segment>,
}

/// Per-queue state: ring location and the device's consumption cursor.
#[derive(Debug, Clone)]
pub struct SplitVirtqueue {
    pub pfn: u32,
    pub size: u16,
    pub last_avail_idx: u16,
    /// Guest-physical addresses of the descriptor table, available ring and used ring.
    desc_gpa: usize,
    avail_gpa: usize,
    used_gpa: usize,
}

fn rd_u16(ram: &GuestRam, off: usize) -> Option<u16> {
    let mut b = [0u8; 2];
    ram.read(off as u64, &mut b)?;
    Some(u16::from_le_bytes(b))
}

fn rd_u32(ram: &GuestRam, off: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    ram.read(off as u64, &mut b)?;
    Some(u32::from_le_bytes(b))
}

fn rd_u64(ram: &GuestRam, off: usize) -> Option<u64> {
    let mut b = [0u8; 8];
    ram.read(off as u64, &mut b)?;
    Some(u64::from_le_bytes(b))
}

fn wr(ram: &GuestRam, off: usize, bytes: &[u8]) -> Option<()> {
    ram.write(off as u64, bytes)
}

impl SplitVirtqueue {
    /// Bytes spanned by the whole ring (descriptors, avail ring, padding, used ring).
    pub fn footprint(size: u16) -> usize {
        used_ring_offset(size) + 4 + size as usize * core::mem::size_of::<VirtqUsedElem>()
    }

    /// Create a queue at `pfn` (`gpa >> 12`); `None` when the pfn is zero or the
    /// entire ring is not mapped by the domain's RAM extents.
    pub fn new(pfn: u32, ram: &GuestRam) -> Option<Self> {
        if pfn == 0 {
            return None;
        }
        let base = (pfn as usize).checked_mul(4096)?;
        let end = base.checked_add(Self::footprint(QUEUE_SIZE))?;
        if !ram.contains(base as u64, (end - base) as u64) {
            return None;
        }
        Some(Self {
            pfn,
            size: QUEUE_SIZE,
            last_avail_idx: 0,
            desc_gpa: base,
            avail_gpa: base + QUEUE_SIZE as usize * 16,
            used_gpa: base + used_ring_offset(QUEUE_SIZE),
        })
    }

    /// Create a VirtIO 1.0 queue whose three areas sit at independent guest addresses.
    /// `None` when `size` is not a power of two, an area is misaligned or is not guest RAM.
    pub fn new_modern(size: u16, desc: u64, avail: u64, used: u64, ram: &GuestRam) -> Option<Self> {
        let n = size as u64;
        if size == 0 || !size.is_power_of_two() || size > QUEUE_SIZE {
            return None;
        }
        if desc % 16 != 0 || avail % 2 != 0 || used % 4 != 0 {
            return None;
        }
        if !ram.contains(desc, n * 16)
            || !ram.contains(avail, 6 + 2 * n)
            || !ram.contains(used, 6 + 8 * n)
        {
            return None;
        }
        Some(Self {
            pfn: 0,
            size,
            last_avail_idx: 0,
            desc_gpa: desc as usize,
            avail_gpa: avail as usize,
            used_gpa: used as usize,
        })
    }

    fn base(&self) -> usize {
        self.desc_gpa
    }

    fn avail_off(&self) -> usize {
        self.avail_gpa
    }

    fn used_off(&self) -> usize {
        self.used_gpa
    }

    /// Pop the next available descriptor chain, or `None` when the ring is empty
    /// or the chain is malformed (out-of-range descriptor/buffer, loop).
    /// A malformed chain is consumed so the device does not spin on it.
    pub fn pop_chain(&mut self, ram: &GuestRam) -> Option<DescChain> {
        let size = self.size as usize;
        let avail = self.avail_off();
        let avail_idx = rd_u16(ram, avail + 2)?;
        if avail_idx == self.last_avail_idx {
            return None;
        }
        let slot = self.last_avail_idx as usize % size;
        let head = rd_u16(ram, avail + 4 + slot * 2)?;
        self.last_avail_idx = self.last_avail_idx.wrapping_add(1);

        let mut segs = Vec::new();
        let mut idx = head;
        for _ in 0..size {
            if idx as usize >= size {
                return None;
            }
            let d = self.base() + idx as usize * 16;
            let addr = rd_u64(ram, d)?;
            let len = rd_u32(ram, d + 8)?;
            let flags = rd_u16(ram, d + 12)?;
            let next = rd_u16(ram, d + 14)?;
            if !ram.contains(addr, len as u64) {
                return None;
            }
            segs.push((addr, len, flags & VIRTQ_DESC_F_WRITE != 0));
            if flags & VIRTQ_DESC_F_NEXT == 0 {
                return Some(DescChain { head, segs });
            }
            idx = next;
        }
        // Chain longer than the ring: a descriptor loop.
        None
    }

    /// Like [`pop_chain`](Self::pop_chain) but stores the segments in `segs` (no heap
    /// allocation) and returns `(head, segment count)`. A chain with more than `segs.len()`
    /// segments is malformed: consumed and skipped, like a loop.
    pub fn pop_chain_into(&mut self, ram: &GuestRam, segs: &mut [Segment]) -> Option<(u16, usize)> {
        let size = self.size as usize;
        let avail = self.avail_off();
        let avail_idx = rd_u16(ram, avail + 2)?;
        if avail_idx == self.last_avail_idx {
            return None;
        }
        let slot = self.last_avail_idx as usize % size;
        let head = rd_u16(ram, avail + 4 + slot * 2)?;
        self.last_avail_idx = self.last_avail_idx.wrapping_add(1);

        let mut n = 0;
        let mut idx = head;
        for _ in 0..size {
            if idx as usize >= size || n >= segs.len() {
                return None;
            }
            let d = self.base() + idx as usize * 16;
            let addr = rd_u64(ram, d)?;
            let len = rd_u32(ram, d + 8)?;
            let flags = rd_u16(ram, d + 12)?;
            let next = rd_u16(ram, d + 14)?;
            if !ram.contains(addr, len as u64) {
                return None;
            }
            segs[n] = (addr, len, flags & VIRTQ_DESC_F_WRITE != 0);
            n += 1;
            if flags & VIRTQ_DESC_F_NEXT == 0 {
                return Some((head, n));
            }
            idx = next;
        }
        None
    }

    /// Publish a completed chain in the used ring.
    pub fn push_used(&mut self, ram: &GuestRam, head_idx: u16, written_len: u32) -> Option<()> {
        let used = self.used_off();
        let idx = rd_u16(ram, used + 2)?;
        let slot = used + 4 + (idx as usize % self.size as usize) * 8;
        let mut elem = [0u8; 8];
        elem[..4].copy_from_slice(&(head_idx as u32).to_le_bytes());
        elem[4..].copy_from_slice(&written_len.to_le_bytes());
        wr(ram, slot, &elem)?;
        fence(Ordering::Release);
        wr(ram, used + 2, &idx.wrapping_add(1).to_le_bytes())
    }
}
