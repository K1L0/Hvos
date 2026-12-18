//! Transport-independent `virtio-blk` request engine (card 22.0): read-only vs writable mode,
//! `VIRTIO_BLK_T_IN` / `OUT` / `FLUSH` and a fixed-size dirty-sector bitset.
//!
//! The kernel's legacy `virtio-blk` pops descriptor chains and hands each one here as
//! `[header, data..., status]` segments; this module never touches guest memory except through
//! [`BlkMem`], so everything is host-testable.

/// Feature bit 5: the device is read-only (virtio spec 5.2.3). Only offered when not writable.
pub const VIRTIO_BLK_F_RO: u64 = 1 << 5;
pub const VIRTIO_BLK_T_IN: u32 = 0;
pub const VIRTIO_BLK_T_OUT: u32 = 1;
pub const VIRTIO_BLK_T_FLUSH: u32 = 4;
pub const VIRTIO_BLK_S_OK: u8 = 0;
pub const VIRTIO_BLK_S_IOERR: u8 = 1;
pub const VIRTIO_BLK_S_UNSUPP: u8 = 2;

/// Bytes per sector.
pub const SECTOR_SIZE: usize = 512;
/// `u64` words of the dirty bitset: 4096 * 64 = 262144 sectors = 128 MiB, the largest disk.
pub const DIRTY_WORDS: usize = 4096;
/// Sectors the dirty bitset can track.
pub const DIRTY_SECTORS: u64 = DIRTY_WORDS as u64 * 64;

/// Guest RAM access for request data and the request header.
pub trait BlkMem {
    /// Fill `out` from guest-physical `gpa`; `None` if any byte is not guest RAM.
    fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()>;
    /// Copy `data` to guest-physical `gpa`; `None` if any byte is not guest RAM.
    fn write(&self, gpa: u64, data: &[u8]) -> Option<()>;
}

/// Fixed-size bitset with one bit per modified 512-byte sector.
pub struct DirtyBitmap {
    words: [u64; DIRTY_WORDS],
}

impl DirtyBitmap {
    pub const fn new() -> Self {
        Self {
            words: [0; DIRTY_WORDS],
        }
    }

    /// Mark `first..first + count` dirty; sectors beyond [`DIRTY_SECTORS`] are ignored.
    pub fn mark(&mut self, first: u64, count: u64) {
        let end = first.saturating_add(count).min(DIRTY_SECTORS);
        for s in first..end {
            self.words[(s / 64) as usize] |= 1 << (s % 64);
        }
    }

    pub fn is_dirty(&self, sector: u64) -> bool {
        sector < DIRTY_SECTORS && self.words[(sector / 64) as usize] >> (sector % 64) & 1 != 0
    }

    /// Number of dirty sectors.
    pub fn count(&self) -> u64 {
        self.words.iter().map(|w| u64::from(w.count_ones())).sum()
    }

    pub fn clear(&mut self) {
        self.words = [0; DIRTY_WORDS];
    }

    /// The raw words; bit `s % 64` of word `s / 64` is sector `s`.
    pub fn words(&self) -> &[u64; DIRTY_WORDS] {
        &self.words
    }
}

impl Default for DirtyBitmap {
    fn default() -> Self {
        Self::new()
    }
}

/// The request engine of one `virtio-blk` device.
pub struct VirtioBlk {
    writable: bool,
    dirty: DirtyBitmap,
}

impl VirtioBlk {
    pub const fn new(writable: bool) -> Self {
        Self {
            writable,
            dirty: DirtyBitmap::new(),
        }
    }

    pub fn writable(&self) -> bool {
        self.writable
    }

    pub fn set_writable(&mut self, writable: bool) {
        self.writable = writable;
    }

    /// Device feature bits: `VIRTIO_BLK_F_RO` only when read-only.
    pub fn features(&self) -> u64 {
        if self.writable { 0 } else { VIRTIO_BLK_F_RO }
    }

    pub fn dirty(&self) -> &DirtyBitmap {
        &self.dirty
    }

    pub fn dirty_mut(&mut self) -> &mut DirtyBitmap {
        &mut self.dirty
    }

    /// Execute one request chain `segs = [header, data..., status]` (`(gpa, len, device-writable)`)
    /// against `disk`. Returns `(status, data bytes written into guest memory)`; the caller
    /// stores the status byte in the last descriptor.
    pub fn serve(
        &mut self,
        disk: &mut [u8],
        mem: &impl BlkMem,
        segs: &[(u64, u32, bool)],
    ) -> (u8, u32) {
        if segs.len() < 2 {
            return (VIRTIO_BLK_S_IOERR, 0);
        }
        let (_, slen, swritable) = segs[segs.len() - 1];
        if !swritable || slen < 1 {
            return (VIRTIO_BLK_S_IOERR, 0);
        }
        let (haddr, hlen, hwritable) = segs[0];
        let mut h = [0u8; 16];
        if hwritable || hlen < 16 || mem.read(haddr, &mut h).is_none() {
            return (VIRTIO_BLK_S_IOERR, 0);
        }
        let req_type = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
        let sector = u64::from_le_bytes([h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]);
        let data = &segs[1..segs.len() - 1];
        let is_read = match req_type {
            VIRTIO_BLK_T_IN => true,
            VIRTIO_BLK_T_OUT if self.writable => false,
            VIRTIO_BLK_T_OUT => return (VIRTIO_BLK_S_IOERR, 0),
            // The disk is plain memory: every write is already durable, so flush has no work.
            VIRTIO_BLK_T_FLUSH if self.writable => return (VIRTIO_BLK_S_OK, 0),
            VIRTIO_BLK_T_FLUSH => return (VIRTIO_BLK_S_UNSUPP, 0),
            _ => return (VIRTIO_BLK_S_UNSUPP, 0),
        };
        let Some(total) = data
            .iter()
            .try_fold(0u64, |acc, s| acc.checked_add(u64::from(s.1)))
        else {
            return (VIRTIO_BLK_S_IOERR, 0);
        };
        // Reserve room for the trailing 1-byte status written by the caller (`written + 1`).
        if total > u64::from(u32::MAX - 1) {
            return (VIRTIO_BLK_S_IOERR, 0);
        }
        let Some(start) = sector.checked_mul(SECTOR_SIZE as u64) else {
            return (VIRTIO_BLK_S_IOERR, 0);
        };
        if start
            .checked_add(total)
            .is_none_or(|end| end > disk.len() as u64)
        {
            return (VIRTIO_BLK_S_IOERR, 0);
        }
        // Reads fill device-writable buffers, writes consume device-readable ones.
        if data.iter().any(|s| s.2 != is_read) {
            return (VIRTIO_BLK_S_IOERR, 0);
        }
        // Never accept a write the bitset could not record.
        if !is_read && start.saturating_add(total).div_ceil(SECTOR_SIZE as u64) > DIRTY_SECTORS {
            return (VIRTIO_BLK_S_IOERR, 0);
        }
        let mut pos = start as usize;
        for &(addr, len, _) in data {
            let n = len as usize;
            if n == 0 {
                continue;
            }
            let ok = if is_read {
                mem.write(addr, &disk[pos..pos + n]).is_some()
            } else {
                mem.read(addr, &mut disk[pos..pos + n]).is_some()
            };
            if !ok {
                return (VIRTIO_BLK_S_IOERR, 0);
            }
            if !is_read {
                let first = (pos / SECTOR_SIZE) as u64;
                let last = ((pos + n).div_ceil(SECTOR_SIZE)) as u64;
                self.dirty.mark(first, last - first);
            }
            pos += n;
        }
        (VIRTIO_BLK_S_OK, if is_read { total as u32 } else { 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    struct Ram(RefCell<Vec<u8>>);

    impl BlkMem for Ram {
        fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()> {
            let m = self.0.borrow();
            let start = usize::try_from(gpa).ok()?;
            let end = start.checked_add(out.len())?;
            let s = m.get(start..end)?;
            out.copy_from_slice(s);
            Some(())
        }
        fn write(&self, gpa: u64, data: &[u8]) -> Option<()> {
            let mut m = self.0.borrow_mut();
            let start = usize::try_from(gpa).ok()?;
            let end = start.checked_add(data.len())?;
            m.get_mut(start..end)?.copy_from_slice(data);
            Some(())
        }
    }

    const HDR: u64 = 0;
    const STATUS: u64 = 16;

    fn ram() -> Ram {
        Ram(RefCell::new(vec![0; 16384]))
    }

    fn put_hdr(r: &Ram, ty: u32, sector: u64) {
        let mut h = [0u8; 16];
        h[..4].copy_from_slice(&ty.to_le_bytes());
        h[8..].copy_from_slice(&sector.to_le_bytes());
        r.write(HDR, &h).unwrap();
    }

    fn chain(data: &[(u64, u32, bool)]) -> Vec<(u64, u32, bool)> {
        let mut v = vec![(HDR, 16, false)];
        v.extend_from_slice(data);
        v.push((STATUS, 1, true));
        v
    }

    #[test]
    fn read_only_advertises_ro_and_rejects_out() {
        let mut b = VirtioBlk::new(false);
        assert_eq!(b.features(), VIRTIO_BLK_F_RO);
        let r = ram();
        let mut disk = vec![0u8; 4096];
        put_hdr(&r, VIRTIO_BLK_T_OUT, 0);
        let c = chain(&[(1024, 512, false)]);
        assert_eq!(b.serve(&mut disk, &r, &c), (VIRTIO_BLK_S_IOERR, 0));
        assert!(disk.iter().all(|&x| x == 0));
        assert_eq!(b.dirty().count(), 0);
        put_hdr(&r, VIRTIO_BLK_T_FLUSH, 0);
        assert_eq!(b.serve(&mut disk, &r, &chain(&[])).0, VIRTIO_BLK_S_UNSUPP);
    }

    #[test]
    fn read_only_still_reads() {
        let mut b = VirtioBlk::new(false);
        let r = ram();
        let mut disk = vec![0u8; 4096];
        disk[512..1024].fill(0xAB);
        put_hdr(&r, VIRTIO_BLK_T_IN, 1);
        let c = chain(&[(2048, 512, true)]);
        assert_eq!(b.serve(&mut disk, &r, &c), (VIRTIO_BLK_S_OK, 512));
        assert!(r.0.borrow()[2048..2560].iter().all(|&x| x == 0xAB));
    }

    #[test]
    fn writable_omits_ro() {
        assert_eq!(VirtioBlk::new(true).features() & VIRTIO_BLK_F_RO, 0);
    }

    #[test]
    fn multi_descriptor_write_marks_dirty() {
        let mut b = VirtioBlk::new(true);
        let r = ram();
        r.write(2048, &[1u8; 512]).unwrap();
        r.write(4096, &[2u8; 512]).unwrap();
        r.write(6144, &[3u8; 512]).unwrap();
        let mut disk = vec![0u8; 8192];
        put_hdr(&r, VIRTIO_BLK_T_OUT, 2);
        let c = chain(&[(2048, 512, false), (4096, 512, false), (6144, 512, false)]);
        assert_eq!(b.serve(&mut disk, &r, &c), (VIRTIO_BLK_S_OK, 0));
        assert!(disk[1024..1536].iter().all(|&x| x == 1));
        assert!(disk[1536..2048].iter().all(|&x| x == 2));
        assert!(disk[2048..2560].iter().all(|&x| x == 3));
        assert!(disk[..1024].iter().all(|&x| x == 0));
        assert_eq!(b.dirty().count(), 3);
        assert!(!b.dirty().is_dirty(1) && b.dirty().is_dirty(2) && b.dirty().is_dirty(4));
        assert!(!b.dirty().is_dirty(5));
    }

    #[test]
    fn one_descriptor_spanning_sectors_and_clear() {
        let mut b = VirtioBlk::new(true);
        let r = ram();
        let mut disk = vec![0u8; 8192];
        put_hdr(&r, VIRTIO_BLK_T_OUT, 0);
        assert_eq!(b.serve(&mut disk, &r, &chain(&[(1024, 2048, false)])).0, 0);
        assert_eq!(b.dirty().count(), 4);
        b.dirty_mut().clear();
        assert_eq!(b.dirty().count(), 0);
    }

    #[test]
    fn flush_is_ok_when_writable() {
        let mut b = VirtioBlk::new(true);
        let r = ram();
        let mut disk = vec![0u8; 512];
        put_hdr(&r, VIRTIO_BLK_T_FLUSH, 0);
        assert_eq!(b.serve(&mut disk, &r, &chain(&[])), (VIRTIO_BLK_S_OK, 0));
        assert_eq!(b.dirty().count(), 0);
    }

    #[test]
    fn bad_requests_do_not_dirty() {
        let mut b = VirtioBlk::new(true);
        let r = ram();
        let mut disk = vec![0u8; 1024];
        // Past the end of the disk.
        put_hdr(&r, VIRTIO_BLK_T_OUT, 2);
        assert_eq!(b.serve(&mut disk, &r, &chain(&[(1024, 512, false)])).0, 1);
        // Wrong buffer direction.
        put_hdr(&r, VIRTIO_BLK_T_OUT, 0);
        assert_eq!(b.serve(&mut disk, &r, &chain(&[(1024, 512, true)])).0, 1);
        // Data outside guest RAM.
        assert_eq!(
            b.serve(&mut disk, &r, &chain(&[(1 << 20, 512, false)])).0,
            1
        );
        // Unknown type, too-short chain.
        put_hdr(&r, 99, 0);
        assert_eq!(b.serve(&mut disk, &r, &chain(&[])).0, VIRTIO_BLK_S_UNSUPP);
        assert_eq!(b.serve(&mut disk, &r, &[(HDR, 16, false)]).0, 1);
        assert_eq!(b.dirty().count(), 0);
    }

    #[test]
    fn bitmap_bounds() {
        let mut d = DirtyBitmap::new();
        d.mark(DIRTY_SECTORS - 1, 10);
        assert_eq!(d.count(), 1);
        assert!(d.is_dirty(DIRTY_SECTORS - 1) && !d.is_dirty(DIRTY_SECTORS));
        assert_eq!(d.words()[DIRTY_WORDS - 1], 1 << 63);
    }

    #[test]
    fn bitmap_covers_64_mib() {
        // 128 MiB = 262144 sectors (covers both 64 MiB and 128 MiB disks).
        assert_eq!(DIRTY_SECTORS, 262_144);
        let mut d = DirtyBitmap::new();
        d.mark(131_071, 1);
        assert!(d.is_dirty(131_071) && !d.is_dirty(131_070));
        d.mark(262_143, 1);
        assert!(d.is_dirty(262_143) && !d.is_dirty(262_142));
        assert_eq!(d.count(), 2);
    }

    #[test]
    fn write_to_last_sector_of_64_mib_is_dirty() {
        let mut b = VirtioBlk::new(true);
        let mut disk = vec![0u8; 64 << 20];
        let r = ram();
        put_hdr(&r, VIRTIO_BLK_T_OUT, 131_071);
        let c = chain(&[(1024, 512, false)]);
        assert_eq!(b.serve(&mut disk, &r, &c).0, VIRTIO_BLK_S_OK);
        assert!(b.dirty().is_dirty(131_071) && b.dirty().count() == 1);
    }
}
