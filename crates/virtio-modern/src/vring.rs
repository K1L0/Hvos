//! Host-testable Split Virtqueue (vring) walker with strict guest-memory bounds checks,
//! cycle detection, overflow protection, and `virtio-net` scatter/gather helpers (Batch 48B).
//!
//! All guest RAM accesses go through [`VringMem`], so the exact production descriptor walker
//! used by the hypervisor kernel is exercised directly under `cargo test -p virtio-modern`.

use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};

use crate::net::BUF_MAX;

/// Default and maximum ring size of every queue (must be a power of two `<= 64` so the
/// visited-descriptor cycle bitmask fits in a single `u64`).
pub const QUEUE_SIZE: u16 = 64;

/// Descriptor flag: buffer continues via the `next` field.
pub const VIRTQ_DESC_F_NEXT: u16 = 1;
/// Descriptor flag: buffer is device-writable (otherwise device-readable).
pub const VIRTQ_DESC_F_WRITE: u16 = 2;
/// Descriptor flag: buffer contains a table of indirect descriptors (not negotiated here).
pub const VIRTQ_DESC_F_INDIRECT: u16 = 4;

/// One buffer segment of a descriptor chain: `(guest-physical address, length, device-writable)`.
pub type Segment = (u64, u32, bool);

/// A popped descriptor chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescChain {
    /// Index of the head descriptor (reported back in the used ring).
    pub head: u16,
    pub segs: Vec<Segment>,
}

/// Guest RAM abstraction for virtqueue descriptor walking and scatter/gather.
pub trait VringMem {
    /// True when every byte of `gpa..gpa+len` lies inside guest RAM (and `gpa + len` does not
    /// overflow `u64`).
    fn contains(&self, gpa: u64, len: u64) -> bool;
    /// Copy `out.len()` bytes from `gpa`; `None` if any byte is unmapped or overflows.
    fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()>;
    /// Copy `data` to `gpa`; `None` if any byte is unmapped or overflows.
    fn write(&self, gpa: u64, data: &[u8]) -> Option<()>;
}

/// Legacy vring used-ring byte offset (4 KiB page-aligned past descriptor table + avail ring).
pub const fn used_ring_offset(queue_size: u16) -> u64 {
    let desc_bytes = (queue_size as u64) * 16;
    let avail_bytes = 4 + (queue_size as u64) * 2;
    let total = desc_bytes + avail_bytes;
    (total + 4095) & !4095
}

/// Per-queue state: ring location and the device's consumption cursor.
#[derive(Debug, Clone)]
pub struct SplitVirtqueue {
    pub pfn: u32,
    pub size: u16,
    pub last_avail_idx: u16,
    /// Guest-physical addresses of the descriptor table, available ring, and used ring.
    desc_gpa: u64,
    avail_gpa: u64,
    used_gpa: u64,
}

fn rd_u16(ram: &impl VringMem, off: u64) -> Option<u16> {
    let mut b = [0u8; 2];
    ram.read(off, &mut b)?;
    Some(u16::from_le_bytes(b))
}

fn rd_u32(ram: &impl VringMem, off: u64) -> Option<u32> {
    let mut b = [0u8; 4];
    ram.read(off, &mut b)?;
    Some(u32::from_le_bytes(b))
}

fn rd_u64(ram: &impl VringMem, off: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    ram.read(off, &mut b)?;
    Some(u64::from_le_bytes(b))
}

fn wr(ram: &impl VringMem, off: u64, bytes: &[u8]) -> Option<()> {
    ram.write(off, bytes)
}

impl SplitVirtqueue {
    /// Bytes spanned by the whole legacy ring (descriptors, avail ring, padding, used ring).
    pub const fn footprint(size: u16) -> u64 {
        used_ring_offset(size) + 4 + (size as u64) * 8
    }

    /// Create a legacy queue at `pfn` (`gpa >> 12`); `None` when `pfn` is zero, `pfn << 12` +
    /// footprint overflows `u64`, or the ring is not completely covered by guest RAM.
    pub fn new(pfn: u32, ram: &impl VringMem) -> Option<Self> {
        if pfn == 0 {
            return None;
        }
        let base = u64::from(pfn).checked_mul(4096)?;
        let foot = Self::footprint(QUEUE_SIZE);
        base.checked_add(foot)?;
        if !ram.contains(base, foot) {
            return None;
        }
        let avail_gpa = base.checked_add(u64::from(QUEUE_SIZE) * 16)?;
        let used_gpa = base.checked_add(used_ring_offset(QUEUE_SIZE))?;
        Some(Self {
            pfn,
            size: QUEUE_SIZE,
            last_avail_idx: 0,
            desc_gpa: base,
            avail_gpa,
            used_gpa,
        })
    }

    /// Create a VirtIO 1.0 queue whose three areas sit at independent guest addresses.
    /// `None` when `size` is zero / not a power of two / `> QUEUE_SIZE`, any area is misaligned,
    /// any `addr + len` overflows `u64`, or any area is not completely covered by guest RAM.
    pub fn new_modern(
        size: u16,
        desc: u64,
        avail: u64,
        used: u64,
        ram: &impl VringMem,
    ) -> Option<Self> {
        let n = u64::from(size);
        if size == 0 || !size.is_power_of_two() || size > QUEUE_SIZE {
            return None;
        }
        if desc % 16 != 0 || avail % 2 != 0 || used % 4 != 0 {
            return None;
        }
        let desc_len = n * 16;
        let avail_len = 6 + 2 * n;
        let used_len = 6 + 8 * n;
        desc.checked_add(desc_len)?;
        avail.checked_add(avail_len)?;
        used.checked_add(used_len)?;
        if !ram.contains(desc, desc_len)
            || !ram.contains(avail, avail_len)
            || !ram.contains(used, used_len)
        {
            return None;
        }
        Some(Self {
            pfn: 0,
            size,
            last_avail_idx: 0,
            desc_gpa: desc,
            avail_gpa: avail,
            used_gpa: used,
        })
    }

    /// Pop the next available descriptor chain, or `None` when the ring is empty, `avail_idx`
    /// is out-of-spec (`avail_idx - last_avail_idx > size`), or the chain is malformed
    /// (out-of-range descriptor/buffer, `addr + len` wraparound, indirect flag, or cycle).
    /// A malformed chain is consumed so the device does not spin on it.
    pub fn pop_chain(&mut self, ram: &impl VringMem) -> Option<DescChain> {
        let mut buf = [(0u64, 0u32, false); QUEUE_SIZE as usize];
        let (head, n) = self.pop_chain_into(ram, &mut buf)?;
        Some(DescChain {
            head,
            segs: buf[..n].to_vec(),
        })
    }

    /// Like [`pop_chain`](Self::pop_chain) but stores segments into `segs` without heap
    /// allocation, returning `(head, segment count)`. A chain with more than `segs.len()`
    /// segments, a cyclic `next` chain, an `addr + len` overflow, an unnegotiated indirect flag,
    /// or an out-of-bounds buffer is consumed and skipped.
    pub fn pop_chain_into(
        &mut self,
        ram: &impl VringMem,
        segs: &mut [Segment],
    ) -> Option<(u16, usize)> {
        let size = self.size;
        if size == 0 || size > QUEUE_SIZE {
            return None;
        }
        let avail_idx = rd_u16(ram, self.avail_gpa.checked_add(2)?)?;
        let pending = avail_idx.wrapping_sub(self.last_avail_idx);
        if pending == 0 || pending > size {
            return None;
        }
        let slot = u64::from(self.last_avail_idx % size);
        let head = rd_u16(ram, self.avail_gpa.checked_add(4 + slot * 2)?)?;
        self.last_avail_idx = self.last_avail_idx.wrapping_add(1);

        let mut n = 0usize;
        let mut idx = head;
        let mut visited = 0u64;
        for _ in 0..size {
            if idx >= size || n >= segs.len() {
                return None;
            }
            let bit = 1u64 << idx;
            if visited & bit != 0 {
                // Cyclic `VRING_DESC_F_NEXT` chain detected.
                return None;
            }
            visited |= bit;

            let d = self.desc_gpa.checked_add(u64::from(idx) * 16)?;
            let addr = rd_u64(ram, d)?;
            let len = rd_u32(ram, d.checked_add(8)?)?;
            let flags = rd_u16(ram, d.checked_add(12)?)?;
            let next = rd_u16(ram, d.checked_add(14)?)?;
            if flags & VIRTQ_DESC_F_INDIRECT != 0 {
                return None;
            }
            let len64 = u64::from(len);
            addr.checked_add(len64)?;
            if !ram.contains(addr, len64) {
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
    pub fn push_used(
        &mut self,
        ram: &impl VringMem,
        head_idx: u16,
        written_len: u32,
    ) -> Option<()> {
        if self.size == 0 || head_idx >= self.size {
            return None;
        }
        let idx = rd_u16(ram, self.used_gpa.checked_add(2)?)?;
        let slot = self
            .used_gpa
            .checked_add(4 + u64::from(idx % self.size) * 8)?;
        let mut elem = [0u8; 8];
        elem[..4].copy_from_slice(&u32::from(head_idx).to_le_bytes());
        elem[4..].copy_from_slice(&written_len.to_le_bytes());
        wr(ram, slot, &elem)?;
        fence(Ordering::Release);
        wr(
            ram,
            self.used_gpa.checked_add(2)?,
            &idx.wrapping_add(1).to_le_bytes(),
        )
    }
}

/// Gather a `virtio-net` transmit descriptor chain into `out` (`<= BUF_MAX` bytes).
/// Rejects device-writable TX descriptors, integer overflow in segment totals, buffers longer
/// than `BUF_MAX`, and unreadable guest memory.
pub fn gather_net_tx(
    ram: &impl VringMem,
    segs: &[Segment],
    out: &mut [u8; BUF_MAX],
) -> Option<usize> {
    let mut len = 0usize;
    for &(addr, l, writable) in segs {
        if writable {
            return None;
        }
        let l = l as usize;
        let end = len.checked_add(l)?;
        if end > out.len() {
            return None;
        }
        ram.read(addr, &mut out[len..end])?;
        len = end;
    }
    Some(len)
}

/// Scatter a `virtio-net` receive buffer (`header + frame`) across device-writable descriptors.
/// Returns `Some(data.len() as u32)` when all bytes were written, or `None` if the guest's
/// chain was too small, contained a read-only descriptor before completion, or had unmapped RAM.
pub fn scatter_net_rx(ram: &impl VringMem, segs: &[Segment], data: &[u8]) -> Option<u32> {
    let total = data.len();
    let mut off = 0usize;
    for &(addr, l, writable) in segs {
        if off == total {
            break;
        }
        if !writable {
            return None;
        }
        let k = (l as usize).min(total - off);
        ram.write(addr, &data[off..off + k])?;
        off += k;
    }
    if off == total {
        u32::try_from(total).ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blk::{
        BlkMem, VIRTIO_BLK_S_IOERR, VIRTIO_BLK_S_OK, VIRTIO_BLK_T_IN, VIRTIO_BLK_T_OUT, VirtioBlk,
    };
    use crate::net::{ETH_HDR_LEN, FRAME_MAX, FrameError, HDR_LEN, NetCore};
    use alloc::vec;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    /// Deterministic PRNG (xorshift64*) with zero external dependencies.
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed.max(1))
        }
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn next_u32(&mut self) -> u32 {
            self.next_u64() as u32
        }
        fn next_u16(&mut self) -> u16 {
            self.next_u64() as u16
        }
    }

    /// Flat guest RAM backed by a `Vec<u8>` at `base..base + len`, with strict overflow checks.
    struct TestRam {
        base: u64,
        mem: RefCell<Vec<u8>>,
    }

    impl TestRam {
        fn new(base: u64, len: usize) -> Self {
            Self {
                base,
                mem: RefCell::new(vec![0u8; len]),
            }
        }

        fn range(&self, gpa: u64, len: u64) -> Option<(usize, usize)> {
            let end = gpa.checked_add(len)?;
            let ram_len = self.mem.borrow().len() as u64;
            let ram_end = self.base.checked_add(ram_len)?;
            if gpa < self.base || end > ram_end {
                return None;
            }
            let s = usize::try_from(gpa - self.base).ok()?;
            let e = usize::try_from(end - self.base).ok()?;
            Some((s, e))
        }

        fn put(&self, gpa: u64, data: &[u8]) {
            VringMem::write(self, gpa, data).unwrap();
        }

        fn write_desc(&self, desc_gpa: u64, idx: u16, addr: u64, len: u32, flags: u16, next: u16) {
            let off = desc_gpa + u64::from(idx) * 16;
            self.put(off, &addr.to_le_bytes());
            self.put(off + 8, &len.to_le_bytes());
            self.put(off + 12, &flags.to_le_bytes());
            self.put(off + 14, &next.to_le_bytes());
        }

        fn set_avail(&self, avail_gpa: u64, slot: u16, head: u16, new_idx: u16) {
            self.put(avail_gpa + 4 + u64::from(slot) * 2, &head.to_le_bytes());
            self.put(avail_gpa + 2, &new_idx.to_le_bytes());
        }
    }

    impl VringMem for TestRam {
        fn contains(&self, gpa: u64, len: u64) -> bool {
            self.range(gpa, len).is_some()
        }
        fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()> {
            let (s, e) = self.range(gpa, out.len() as u64)?;
            out.copy_from_slice(&self.mem.borrow()[s..e]);
            Some(())
        }
        fn write(&self, gpa: u64, data: &[u8]) -> Option<()> {
            let (s, e) = self.range(gpa, data.len() as u64)?;
            self.mem.borrow_mut()[s..e].copy_from_slice(data);
            Some(())
        }
    }

    impl BlkMem for TestRam {
        fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()> {
            VringMem::read(self, gpa, out)
        }
        fn write(&self, gpa: u64, data: &[u8]) -> Option<()> {
            VringMem::write(self, gpa, data)
        }
    }

    const DESC_GPA: u64 = 0x1000;
    const AVAIL_GPA: u64 = 0x2000;
    const USED_GPA: u64 = 0x3000;
    const DATA_GPA: u64 = 0x4000;
    const RAM_LEN: usize = 0x1_0000; // 64 KiB

    #[test]
    fn rejects_misaligned_and_invalid_queue_geometry() {
        let ram = TestRam::new(0, RAM_LEN);
        // Zero, non-power-of-two, and > QUEUE_SIZE.
        assert!(SplitVirtqueue::new_modern(0, DESC_GPA, AVAIL_GPA, USED_GPA, &ram).is_none());
        assert!(SplitVirtqueue::new_modern(3, DESC_GPA, AVAIL_GPA, USED_GPA, &ram).is_none());
        assert!(SplitVirtqueue::new_modern(128, DESC_GPA, AVAIL_GPA, USED_GPA, &ram).is_none());
        // Misaligned desc (16), avail (2), used (4).
        assert!(SplitVirtqueue::new_modern(16, DESC_GPA + 8, AVAIL_GPA, USED_GPA, &ram).is_none());
        assert!(SplitVirtqueue::new_modern(16, DESC_GPA, AVAIL_GPA + 1, USED_GPA, &ram).is_none());
        assert!(SplitVirtqueue::new_modern(16, DESC_GPA, AVAIL_GPA, USED_GPA + 2, &ram).is_none());
        // Address overflow (`u64::MAX - ...`).
        assert!(SplitVirtqueue::new_modern(16, u64::MAX - 15, AVAIL_GPA, USED_GPA, &ram).is_none());
        assert!(SplitVirtqueue::new_modern(16, DESC_GPA, u64::MAX - 1, USED_GPA, &ram).is_none());
        assert!(SplitVirtqueue::new_modern(16, DESC_GPA, AVAIL_GPA, u64::MAX - 3, &ram).is_none());
        // Legacy PFN 0 and PFN overflow.
        assert!(SplitVirtqueue::new(0, &ram).is_none());
        assert!(SplitVirtqueue::new(u32::MAX, &ram).is_none());
        // Out of RAM bounds.
        assert!(
            SplitVirtqueue::new_modern(64, RAM_LEN as u64 - 16, AVAIL_GPA, USED_GPA, &ram)
                .is_none()
        );
    }

    #[test]
    fn rejects_gpa_len_wraparound_and_oob_descriptors() {
        let ram = TestRam::new(0, RAM_LEN);
        let mut vq = SplitVirtqueue::new_modern(16, DESC_GPA, AVAIL_GPA, USED_GPA, &ram).unwrap();

        let bad_cases = [
            (u64::MAX, 1u32),
            (u64::MAX - 7, 16u32),
            (u64::MAX - 0x100, u32::MAX),
            (RAM_LEN as u64, 1u32),
            (RAM_LEN as u64 - 4, 8u32),
            (DATA_GPA, u32::MAX),
        ];
        for (i, &(addr, len)) in bad_cases.iter().enumerate() {
            ram.write_desc(DESC_GPA, 0, addr, len, 0, 0);
            ram.set_avail(AVAIL_GPA, (i % 16) as u16, 0, (i + 1) as u16);
            assert_eq!(vq.pop_chain(&ram), None, "case {i} must be rejected");
        }
    }

    #[test]
    fn rejects_cyclic_and_oversized_and_indirect_chains() {
        let ram = TestRam::new(0, RAM_LEN);
        let mut vq = SplitVirtqueue::new_modern(8, DESC_GPA, AVAIL_GPA, USED_GPA, &ram).unwrap();

        // 1. Self-loop: 0 -> 0.
        ram.write_desc(DESC_GPA, 0, DATA_GPA, 64, VIRTQ_DESC_F_NEXT, 0);
        ram.set_avail(AVAIL_GPA, 0, 0, 1);
        assert_eq!(vq.pop_chain(&ram), None);

        // 2. Two-node cycle: 0 -> 1 -> 0.
        ram.write_desc(DESC_GPA, 0, DATA_GPA, 64, VIRTQ_DESC_F_NEXT, 1);
        ram.write_desc(DESC_GPA, 1, DATA_GPA + 64, 64, VIRTQ_DESC_F_NEXT, 0);
        ram.set_avail(AVAIL_GPA, 1, 0, 2);
        assert_eq!(vq.pop_chain(&ram), None);

        // 3. Multi-hop lasso cycle: 0 -> 1 -> 2 -> 3 -> 1.
        ram.write_desc(DESC_GPA, 0, DATA_GPA, 16, VIRTQ_DESC_F_NEXT, 1);
        ram.write_desc(DESC_GPA, 1, DATA_GPA, 16, VIRTQ_DESC_F_NEXT, 2);
        ram.write_desc(DESC_GPA, 2, DATA_GPA, 16, VIRTQ_DESC_F_NEXT, 3);
        ram.write_desc(DESC_GPA, 3, DATA_GPA, 16, VIRTQ_DESC_F_NEXT, 1);
        ram.set_avail(AVAIL_GPA, 2, 0, 3);
        assert_eq!(vq.pop_chain(&ram), None);

        // 4. Out-of-bounds `next` index (>= size).
        ram.write_desc(DESC_GPA, 0, DATA_GPA, 16, VIRTQ_DESC_F_NEXT, 8);
        ram.set_avail(AVAIL_GPA, 3, 0, 4);
        assert_eq!(vq.pop_chain(&ram), None);

        // 5. Unnegotiated `VIRTQ_DESC_F_INDIRECT`.
        ram.write_desc(DESC_GPA, 0, DATA_GPA, 16, VIRTQ_DESC_F_INDIRECT, 0);
        ram.set_avail(AVAIL_GPA, 4, 0, 5);
        assert_eq!(vq.pop_chain(&ram), None);

        // 6. Oversized chain relative to caller's `segs` buffer (3 segments into 2-slot slice).
        ram.write_desc(DESC_GPA, 0, DATA_GPA, 16, VIRTQ_DESC_F_NEXT, 1);
        ram.write_desc(DESC_GPA, 1, DATA_GPA, 16, VIRTQ_DESC_F_NEXT, 2);
        ram.write_desc(DESC_GPA, 2, DATA_GPA, 16, 0, 0);
        ram.set_avail(AVAIL_GPA, 5, 0, 6);
        let mut small = [(0u64, 0u32, false); 2];
        assert_eq!(vq.pop_chain_into(&ram, &mut small), None);

        // 7. Out-of-spec `avail_idx` gap (> queue_size): rejected without advancing `last_avail_idx`.
        let before = vq.last_avail_idx;
        ram.set_avail(AVAIL_GPA, 6, 0, before.wrapping_add(100));
        assert_eq!(vq.pop_chain(&ram), None);
        assert_eq!(vq.last_avail_idx, before);
    }

    #[test]
    fn malformed_net_and_blk_headers_never_panic_or_corrupt() {
        let ram = TestRam::new(0, RAM_LEN);
        let mut net = NetCore::new();
        let mut buf = [0u8; BUF_MAX];

        // virtio-net: header too short (< 12), header-only (< 26), oversized (> BUF_MAX),
        // writable TX descriptor, and segment sum overflow.
        for bad_len in [0u32, 1, 11, 12, 25, (BUF_MAX + 1) as u32, u32::MAX] {
            let segs = [(DATA_GPA, bad_len, false)];
            if let Some(n) = gather_net_tx(&ram, &segs, &mut buf) {
                assert_eq!(net.guest_transmit(&buf[..n]), Err(FrameError::BadLength));
            }
        }
        // Writable TX segment must be rejected.
        assert_eq!(gather_net_tx(&ram, &[(DATA_GPA, 64, true)], &mut buf), None);
        // Split TX segment overflow: `u32::MAX` + `16`.
        assert_eq!(
            gather_net_tx(
                &ram,
                &[(DATA_GPA, 16, false), (DATA_GPA, u32::MAX, false)],
                &mut buf
            ),
            None
        );
        // Valid 12B hdr + 14B eth frame succeeds.
        assert_eq!(
            gather_net_tx(
                &ram,
                &[
                    (DATA_GPA, HDR_LEN as u32, false),
                    (DATA_GPA + 64, ETH_HDR_LEN as u32, false)
                ],
                &mut buf
            ),
            Some(HDR_LEN + ETH_HDR_LEN)
        );
        assert!(net.guest_transmit(&buf[..HDR_LEN + ETH_HDR_LEN]).is_ok());

        // RX scatter: read-only descriptor or undersized buffer fails cleanly.
        let frame = vec![0xAAu8; HDR_LEN + 60];
        assert_eq!(
            scatter_net_rx(&ram, &[(DATA_GPA, 128, false)], &frame),
            None
        );
        assert_eq!(scatter_net_rx(&ram, &[(DATA_GPA, 10, true)], &frame), None);
        assert_eq!(
            scatter_net_rx(
                &ram,
                &[(DATA_GPA, 32, true), (DATA_GPA + 32, 64, true)],
                &frame
            ),
            Some(frame.len() as u32)
        );

        // virtio-blk: short header (< 16), writable header, missing/non-writable/0-len status,
        // sector overflow (`u64::MAX`), and multi-segment total > u32::MAX.
        let mut blk = VirtioBlk::new(true);
        let mut disk = vec![0x55u8; 4096];
        let mut hdr = [0u8; 16];
        hdr[..4].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
        hdr[8..16].copy_from_slice(&0u64.to_le_bytes());
        ram.put(DATA_GPA, &hdr);

        // Non-writable status descriptor must NOT mutate disk or dirty bitmap!
        assert_eq!(
            blk.serve(
                &mut disk,
                &ram,
                &[
                    (DATA_GPA, 16, false),
                    (DATA_GPA + 64, 512, false),
                    (DATA_GPA + 1024, 1, false)
                ]
            ),
            (VIRTIO_BLK_S_IOERR, 0)
        );
        assert!(disk.iter().all(|&b| b == 0x55));
        assert_eq!(blk.dirty().count(), 0);

        // Zero-length status descriptor must NOT mutate disk!
        assert_eq!(
            blk.serve(
                &mut disk,
                &ram,
                &[
                    (DATA_GPA, 16, false),
                    (DATA_GPA + 64, 512, false),
                    (DATA_GPA + 1024, 0, true)
                ]
            ),
            (VIRTIO_BLK_S_IOERR, 0)
        );
        assert!(disk.iter().all(|&b| b == 0x55));

        // Short header (< 16) and writable header.
        for &(hlen, hw) in &[(0u32, false), (15, false), (16, true)] {
            assert_eq!(
                blk.serve(
                    &mut disk,
                    &ram,
                    &[(DATA_GPA, hlen, hw), (DATA_GPA + 1024, 1, true)]
                ),
                (VIRTIO_BLK_S_IOERR, 0)
            );
        }

        // Sector overflow (`u64::MAX`) on read.
        hdr[..4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
        hdr[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        ram.put(DATA_GPA, &hdr);
        assert_eq!(
            blk.serve(
                &mut disk,
                &ram,
                &[
                    (DATA_GPA, 16, false),
                    (DATA_GPA + 64, 512, true),
                    (DATA_GPA + 1024, 1, true)
                ]
            ),
            (VIRTIO_BLK_S_IOERR, 0)
        );

        // Multi-segment total overflow (`u32::MAX` + `u32::MAX`).
        hdr[8..16].copy_from_slice(&0u64.to_le_bytes());
        ram.put(DATA_GPA, &hdr);
        assert_eq!(
            blk.serve(
                &mut disk,
                &ram,
                &[
                    (DATA_GPA, 16, false),
                    (DATA_GPA + 64, u32::MAX, true),
                    (DATA_GPA + 64, u32::MAX, true),
                    (DATA_GPA + 1024, 1, true),
                ]
            ),
            (VIRTIO_BLK_S_IOERR, 0)
        );
        // Valid 512-byte read still succeeds.
        assert_eq!(
            blk.serve(
                &mut disk,
                &ram,
                &[
                    (DATA_GPA, 16, false),
                    (DATA_GPA + 64, 512, true),
                    (DATA_GPA + 1024, 1, true)
                ]
            ),
            (VIRTIO_BLK_S_OK, 512)
        );
    }

    #[test]
    fn fuzz_property_4000_adversarial_vrings_never_panic_or_loop() {
        let mut rng = Rng::new(0x48B0_C0DE_CAFE_BEEF);
        let ram = TestRam::new(0, RAM_LEN);
        let mut blk = VirtioBlk::new(true);
        let mut disk = vec![0u8; 8192];
        let mut net = NetCore::new();
        let mut tx_buf = [0u8; BUF_MAX];
        let rx_payload = vec![0x42u8; HDR_LEN + FRAME_MAX.min(64)];

        let mut valid_chains = 0usize;
        for iter in 0..4000usize {
            let size = 1u16 << (rng.next_u16() % 7); // 1, 2, 4, 8, 16, 32, 64
            let mut vq =
                SplitVirtqueue::new_modern(size, DESC_GPA, AVAIL_GPA, USED_GPA, &ram).unwrap();
            vq.last_avail_idx = rng.next_u16();

            // Populate descriptor table with a mix of adversarial edge cases and in-bounds buffers.
            for idx in 0..size {
                let addr = match rng.next_u16() % 6 {
                    0 => u64::MAX - u64::from(rng.next_u16() % 64),
                    1 => (RAM_LEN as u64).saturating_sub(u64::from(rng.next_u16() % 32)),
                    2 => rng.next_u64(),
                    _ => DATA_GPA + u64::from(rng.next_u16() % 4096),
                };
                let len = match rng.next_u16() % 6 {
                    0 => u32::MAX,
                    1 => 0,
                    2 => rng.next_u32(),
                    3 => (rng.next_u16() % 32) as u32,
                    _ => (rng.next_u16() % 2048) as u32,
                };
                let flags = match rng.next_u16() % 8 {
                    0 => VIRTQ_DESC_F_INDIRECT,
                    1 => VIRTQ_DESC_F_NEXT,
                    2 => VIRTQ_DESC_F_NEXT | VIRTQ_DESC_F_WRITE,
                    3 => VIRTQ_DESC_F_WRITE,
                    4 => rng.next_u16(),
                    _ => 0,
                };
                let next = if rng.next_u16() % 4 == 0 {
                    rng.next_u16() // potentially out-of-range
                } else {
                    rng.next_u16() % size // potentially cyclic
                };
                ram.write_desc(DESC_GPA, idx, addr, len, flags, next);
            }

            // Write random header bytes into DATA_GPA so virtio-blk sees fuzzed req_type/sector.
            let mut hdr = [0u8; 16];
            hdr[..8].copy_from_slice(&rng.next_u64().to_le_bytes());
            hdr[8..16].copy_from_slice(&rng.next_u64().to_le_bytes());
            ram.put(DATA_GPA, &hdr);

            // Pick avail_idx: sometimes valid (1..=size ahead, including u16 wraparound),
            // sometimes malicious (> size ahead).
            let delta = if iter % 5 == 0 {
                size + 1 + (rng.next_u16() % 500)
            } else {
                1 + (rng.next_u16() % size)
            };
            let head = if iter % 7 == 0 {
                size + (rng.next_u16() % 16)
            } else {
                rng.next_u16() % size
            };
            let slot = vq.last_avail_idx % size;
            ram.set_avail(AVAIL_GPA, slot, head, vq.last_avail_idx.wrapping_add(delta));

            if let Some(chain) = vq.pop_chain(&ram) {
                valid_chains += 1;
                // Invariant 1: head < size, 1 <= segs.len() <= size.
                assert!(chain.head < size);
                assert!(!chain.segs.is_empty() && chain.segs.len() <= size as usize);
                // Invariant 2: every returned segment is in-bounds and overflow-free.
                for &(a, l, _) in &chain.segs {
                    assert!(a.checked_add(u64::from(l)).is_some());
                    assert!(ram.contains(a, u64::from(l)));
                }
                // Feed fuzzed chain into virtio-blk and virtio-net handlers: must never panic.
                let (_, written) = blk.serve(&mut disk, &ram, &chain.segs);
                assert!(written <= u32::MAX - 1);
                if let Some(n) = gather_net_tx(&ram, &chain.segs, &mut tx_buf) {
                    let _ = net.guest_transmit(&tx_buf[..n]);
                    if net.tx.is_full() {
                        net.tx.clear();
                    }
                }
                let _ = scatter_net_rx(&ram, &chain.segs, &rx_payload);
                assert!(vq.push_used(&ram, chain.head, written).is_some());
            }
        }
        // Ensure the fuzzer actually exercised a substantial number of valid popped chains too.
        assert!(
            valid_chains > 200,
            "too few valid chains fuzzed: {valid_chains}"
        );
    }
}
