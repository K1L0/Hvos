//! Split virtqueue (legacy vring) walker with bounds-checked guest RAM access.
//!
//! All accesses go through checked slice indexing on the domain's RAM, so a
//! hostile guest can never make the walker touch memory outside `0..ram.len()`.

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
}

fn rd_u16(ram: &[u8], off: usize) -> Option<u16> {
    let b = ram.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn rd_u32(ram: &[u8], off: usize) -> Option<u32> {
    let b = ram.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn rd_u64(ram: &[u8], off: usize) -> Option<u64> {
    let b = ram.get(off..off.checked_add(8)?)?;
    let mut a = [0u8; 8];
    a.copy_from_slice(b);
    Some(u64::from_le_bytes(a))
}

fn wr(ram: &mut [u8], off: usize, bytes: &[u8]) -> Option<()> {
    ram.get_mut(off..off.checked_add(bytes.len())?)?
        .copy_from_slice(bytes);
    Some(())
}

impl SplitVirtqueue {
    /// Bytes spanned by the whole ring (descriptors, avail ring, padding, used ring).
    pub fn footprint(size: u16) -> usize {
        used_ring_offset(size) + 4 + size as usize * core::mem::size_of::<VirtqUsedElem>()
    }

    /// Create a queue at `pfn` (`gpa >> 12`); `None` when the pfn is zero or the
    /// entire ring does not lie inside `0..ram_bytes`.
    pub fn new(pfn: u32, ram_bytes: usize) -> Option<Self> {
        if pfn == 0 {
            return None;
        }
        let base = (pfn as usize).checked_mul(4096)?;
        let end = base.checked_add(Self::footprint(QUEUE_SIZE))?;
        if end > ram_bytes {
            return None;
        }
        Some(Self {
            pfn,
            size: QUEUE_SIZE,
            last_avail_idx: 0,
        })
    }

    fn base(&self) -> usize {
        self.pfn as usize * 4096
    }

    fn avail_off(&self) -> usize {
        self.base() + self.size as usize * 16
    }

    fn used_off(&self) -> usize {
        self.base() + used_ring_offset(self.size)
    }

    /// Pop the next available descriptor chain, or `None` when the ring is empty
    /// or the chain is malformed (out-of-range descriptor/buffer, loop).
    /// A malformed chain is consumed so the device does not spin on it.
    pub fn pop_chain(&mut self, ram: &mut [u8]) -> Option<DescChain> {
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
            let end = addr.checked_add(len as u64)?;
            if end > ram.len() as u64 {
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

    /// Publish a completed chain in the used ring.
    pub fn push_used(&mut self, ram: &mut [u8], head_idx: u16, written_len: u32) -> Option<()> {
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
