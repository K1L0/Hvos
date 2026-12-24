//! Emulated legacy virtio devices behind the per-domain I/O window `0xC000..=0xC0BF`:
//! a `virtio-console` (BAR0 `0xC000`), a `virtio-blk` with a 64 KiB ramdisk (BAR0 `0xC040`) and a
//! `virtio-vsock` with a hypervisor-side echo service on host CID 2 (BAR0 `0xC080`).
//!
//! Register access is plain port I/O; queue processing happens synchronously inside the
//! `QUEUE_NOTIFY` write. A device that completed work returns the virtual IRQ to assert.

use crate::virtqueue::{DescChain, QUEUE_SIZE, SplitVirtqueue};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use gmem::Extents;
use virtio_defs::{
    VIRTIO_REG_DEV_CFG, VIRTIO_REG_DEVICE_FEATURES, VIRTIO_REG_DEVICE_STATUS,
    VIRTIO_REG_GUEST_FEATURES, VIRTIO_REG_ISR_STATUS, VIRTIO_REG_QUEUE_NOTIFY,
    VIRTIO_REG_QUEUE_PFN, VIRTIO_REG_QUEUE_SELECT, VIRTIO_REG_QUEUE_SIZE,
};
use virtio_modern::blk::{BlkMem, VirtioBlk as BlkEngine};
use virtio_modern::gpu;
use virtio_modern::gpu2d::{self, Gpu2d, GuestMem};
use virtio_modern::input::{self, InputEvent};
use virtio_modern::net::{self, FrameError};
use virtio_modern::{self as vm, CommonCfg, Event};

pub use crate::virtio_snd::{SND_BASE, SND_IRQ, VirtioSnd};

/// I/O window of the console and of the blk device.
pub const CONSOLE_BASE: u16 = 0xC000;
pub const BLK_BASE: u16 = 0xC040;
pub const VIRTIO_PORT_FIRST: u16 = CONSOLE_BASE;
pub const VSOCK_BASE: u16 = 0xC080;
pub const BLK2_BASE: u16 = 0xC0C0;
pub const VIRTIO_PORT_LAST: u16 = BLK4_BASE + 0x1F;

/// Virtual IRQ vectors.
pub const CONSOLE_IRQ: u8 = 0x41;
pub const BLK_IRQ: u8 = 0x42;
pub const VSOCK_IRQ: u8 = 0x43;
/// Legacy vector reported for the virtio-gpu interrupt (GSI 13) in synthetic domains.
pub const GPU_IRQ: u8 = 0x44;
/// Legacy vector reported for the virtio-input interrupt (GSI 14) in synthetic domains.
pub const INPUT_IRQ: u8 = 0x45;
/// Legacy vector reported for the virtio-net interrupt (GSI 15) in synthetic domains.
pub const NET_IRQ: u8 = 0x46;
/// Legacy vector reported for the secondary read-only virtio-blk (`/dev/vdb`, GSI 16).
pub const BLK2_IRQ: u8 = 0x47;
/// Legacy vectors reported for the writable slice-offset virtio-blk devices (card 41.1): the CoW
/// upperdir (`/dev/vdc`, `00:09.0`) and the `/home` partition (`/dev/vdd`, `00:0A.0`).
pub const BLK3_IRQ: u8 = 0x49;
pub const BLK4_IRQ: u8 = 0x4A;
/// BAR0 bases of slot 9 (`blk3`, CoW slice) and slot 10 (`blk4`, `/home` slice); 32-byte I/O bars
/// just past `SND_BASE` (`0xC0E0`), clear of the `0xC000..=0xC0FF` blk2/snd window.
pub const BLK3_BASE: u16 = 0xC100;
pub const BLK4_BASE: u16 = 0xC120;

/// Ramdisk geometry: 128 sectors of 512 bytes = 64 KiB.
pub const SECTOR_SIZE: usize = 512;
pub const DISK_SECTORS: u64 = 128;
pub const DISK_BYTES: usize = DISK_SECTORS as usize * SECTOR_SIZE;

/// Longest console message logged per chain (the rest is dropped).
const MAX_LOG_BYTES: usize = 256;

/// Register state shared by legacy virtio devices (`NQ` queues).
pub(crate) struct Regs<const NQ: usize> {
    guest_features: u32,
    queue_sel: u16,
    status: u8,
    pub(crate) isr_status: u8,
    pub(crate) queues: [Option<SplitVirtqueue>; NQ],
}

impl<const NQ: usize> Regs<NQ> {
    pub(crate) const fn new() -> Self {
        Self {
            guest_features: 0,
            queue_sel: 0,
            status: 0,
            isr_status: 0,
            queues: [const { None }; NQ],
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    /// One byte of the register file at `off`; `cfg` is the device-specific config space.
    /// Reading `ISR_STATUS` clears it.
    fn read_byte(&mut self, off: u16, cfg: &[u8]) -> u8 {
        let sel = self.queue_sel as usize;
        let pfn = self
            .queues
            .get(sel)
            .and_then(|q| q.as_ref())
            .map_or(0, |q| q.pfn);
        let size = if sel < NQ { QUEUE_SIZE } else { 0 };
        let byte = |v: u32, base: u16| (v >> ((off - base) * 8)) as u8;
        match off {
            o if (VIRTIO_REG_DEVICE_FEATURES..VIRTIO_REG_DEVICE_FEATURES + 4).contains(&o) => 0,
            o if (VIRTIO_REG_GUEST_FEATURES..VIRTIO_REG_GUEST_FEATURES + 4).contains(&o) => {
                byte(self.guest_features, VIRTIO_REG_GUEST_FEATURES)
            }
            o if (VIRTIO_REG_QUEUE_PFN..VIRTIO_REG_QUEUE_PFN + 4).contains(&o) => {
                byte(pfn, VIRTIO_REG_QUEUE_PFN)
            }
            o if (VIRTIO_REG_QUEUE_SIZE..VIRTIO_REG_QUEUE_SIZE + 2).contains(&o) => {
                byte(size as u32, VIRTIO_REG_QUEUE_SIZE)
            }
            o if (VIRTIO_REG_QUEUE_SELECT..VIRTIO_REG_QUEUE_SELECT + 2).contains(&o) => {
                byte(self.queue_sel as u32, VIRTIO_REG_QUEUE_SELECT)
            }
            VIRTIO_REG_DEVICE_STATUS => self.status,
            VIRTIO_REG_ISR_STATUS => core::mem::take(&mut self.isr_status),
            o if o >= VIRTIO_REG_DEV_CFG => cfg
                .get((o - VIRTIO_REG_DEV_CFG) as usize)
                .copied()
                .unwrap_or(0),
            _ => 0,
        }
    }

    pub(crate) fn read(&mut self, off: u16, size: u8, cfg: &[u8]) -> u32 {
        let mut v = 0u32;
        for i in 0..size.min(4) as u16 {
            v |= (self.read_byte(off + i, cfg) as u32) << (i * 8);
        }
        v
    }

    /// Handle a register write. Returns the queue index when `QUEUE_NOTIFY` was written.
    pub(crate) fn write(&mut self, off: u16, val: u32, ram: &GuestRam) -> Option<u16> {
        match off {
            VIRTIO_REG_GUEST_FEATURES => self.guest_features = val,
            VIRTIO_REG_QUEUE_PFN => {
                if let Some(slot) = self.queues.get_mut(self.queue_sel as usize) {
                    *slot = SplitVirtqueue::new(val, ram);
                }
            }
            VIRTIO_REG_QUEUE_SELECT => self.queue_sel = val as u16,
            VIRTIO_REG_QUEUE_NOTIFY => return Some(val as u16),
            VIRTIO_REG_DEVICE_STATUS => {
                if val as u8 == 0 {
                    self.reset();
                } else {
                    self.status = val as u8;
                }
            }
            _ => {}
        }
        None
    }
}

/// Pop the next chain from queue `q`, skipping malformed chains (which `pop_chain` consumes).
/// `None` once the ring is empty.
pub(crate) fn next_chain(vq: &mut SplitVirtqueue, ram: &GuestRam) -> Option<DescChain> {
    for _ in 0..=QUEUE_SIZE {
        let before = vq.last_avail_idx;
        if let Some(c) = vq.pop_chain(ram) {
            return Some(c);
        }
        if vq.last_avail_idx == before {
            return None; // empty ring
        }
    }
    None
}

/// Like [`next_chain`] but without heap allocation: segments go into `segs`.
fn next_chain_into(
    vq: &mut SplitVirtqueue,
    ram: &GuestRam,
    segs: &mut [crate::virtqueue::Segment],
) -> Option<(u16, usize)> {
    for _ in 0..=QUEUE_SIZE {
        let before = vq.last_avail_idx;
        if let Some(c) = vq.pop_chain_into(ram, segs) {
            return Some(c);
        }
        if vq.last_avail_idx == before {
            return None; // empty ring
        }
    }
    None
}

/// Guest RAM as seen by the devices: GPA accesses walk the domain's RAM extents and go through
/// the HHDM, so rings and buffers may sit in any extent (or straddle adjacent ones).
pub struct GuestRam<'a> {
    extents: &'a Extents,
    hhdm: u64,
}

impl<'a> GuestRam<'a> {
    pub fn new(extents: &'a Extents, hhdm: u64) -> Self {
        Self { extents, hhdm }
    }

    /// True when every byte of `gpa..gpa+len` is guest RAM.
    pub fn contains(&self, gpa: u64, len: u64) -> bool {
        self.extents.covers(gpa, len)
    }

    /// Copy `out.len()` bytes at `gpa` out of guest RAM; `None` (nothing copied) if any byte is unmapped.
    pub fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()> {
        if !self.contains(gpa, out.len() as u64) {
            return None;
        }
        let mut done = 0usize;
        while done < out.len() {
            let (hpa, n) = self
                .extents
                .run(gpa + done as u64, (out.len() - done) as u64)?;
            let n = n as usize;
            // SAFETY: `run` returned `n` bytes inside one RAM extent of this domain, mapped in the
            // HHDM; `out` is a distinct host buffer and the guest is stopped (single CPU).
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (self.hhdm + hpa) as *const u8,
                    out[done..].as_mut_ptr(),
                    n,
                );
            }
            done += n;
        }
        Some(())
    }

    /// Copy `data` into guest RAM at `gpa`; `None` (nothing written) if any byte is unmapped.
    pub fn write(&self, gpa: u64, data: &[u8]) -> Option<()> {
        if !self.contains(gpa, data.len() as u64) {
            return None;
        }
        let mut done = 0usize;
        while done < data.len() {
            let (hpa, n) = self
                .extents
                .run(gpa + done as u64, (data.len() - done) as u64)?;
            let n = n as usize;
            // SAFETY: as in `read`; the destination run lies inside one RAM extent of this domain.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data[done..].as_ptr(),
                    (self.hhdm + hpa) as *mut u8,
                    n,
                );
            }
            done += n;
        }
        Some(())
    }
}

impl GuestMem for GuestRam<'_> {
    fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()> {
        GuestRam::read(self, gpa, out)
    }
}

/// Legacy `virtio-console`: queue 0 = RX (never filled), queue 1 = TX (logged).
pub struct VirtioConsole {
    regs: Regs<2>,
}

impl VirtioConsole {
    pub const fn new() -> Self {
        Self { regs: Regs::new() }
    }

    /// Port I/O at `off` (0..0x40). Returns the IN result and the IRQ to assert, if any.
    pub fn handle_io(
        &mut self,
        dom_id: u32,
        off: u16,
        size: u8,
        is_in: bool,
        val: u32,
        ram: &GuestRam,
    ) -> (u32, Option<u8>) {
        if is_in {
            return (self.regs.read(off, size, &[]), None);
        }
        match self.regs.write(off, val, ram) {
            Some(1) => (0, self.process_tx(dom_id, ram)),
            _ => (0, None),
        }
    }

    fn process_tx(&mut self, dom_id: u32, ram: &GuestRam) -> Option<u8> {
        let vq = self.regs.queues[1].as_mut()?;
        let mut done = false;
        while let Some(chain) = next_chain(vq, ram) {
            let mut msg = String::new();
            let mut n = 0usize;
            for &(addr, len, writable) in &chain.segs {
                if writable {
                    continue; // TX buffers are device-readable
                }
                let want = (len as usize).min(MAX_LOG_BYTES - n);
                let mut buf = [0u8; MAX_LOG_BYTES];
                if ram.read(addr, &mut buf[..want]).is_none() {
                    continue;
                }
                let bytes = &buf[..want];
                for &b in bytes {
                    n += 1;
                    msg.push(match b {
                        0x20..=0x7E => b as char,
                        b'\n' | b'\r' => '\n',
                        _ => '?',
                    });
                }
            }
            let msg = msg.trim_end_matches('\n').replace('\n', " | ");
            arch_x86_64::serial_println!("[virtio-console] (d{}) {}", dom_id, msg);
            if vq.push_used(ram, chain.head, 0).is_some() {
                done = true;
            }
        }
        if done {
            self.regs.isr_status |= 1;
            Some(CONSOLE_IRQ)
        } else {
            None
        }
    }
}

/// Legacy `virtio-blk` with a 64 KiB ramdisk (allocated on first request).
pub struct VirtioBlk {
    regs: Regs<1>,
    disk: Option<Box<[u8]>>,
    /// Writable frame-backed image (cards 13.3/14.2): `(ptr, len)`; replaces the ramdisk.
    image: Option<(*mut u8, usize)>,
    /// Direct host-disk LBA window (`(start_lba, sector_count, read_only)`) bound from an
    /// `HVOSCAT1` catalog image; serves guest `/dev/vda` directly from AHCI without copying the
    /// image into guest/host RAM.
    host_window: Option<(u64, u64, bool)>,
    /// Request engine (card 22.0): read-only/writable mode and the dirty-sector bitset.
    engine: BlkEngine,
}

impl VirtioBlk {
    pub const fn new() -> Self {
        Self {
            regs: Regs::new(),
            disk: None,
            image: None,
            host_window: None,
            engine: BlkEngine::new(true),
        }
    }

    /// Bind this device directly to a bounded host block LBA window `[start_lba, start_lba +
    /// sector_count)`. When `read_only` is true, `VIRTIO_BLK_F_RO` is advertised and every
    /// `VIRTIO_BLK_T_OUT` request is rejected without touching the host disk.
    pub fn set_host_window(&mut self, start_lba: u64, sector_count: u64, read_only: bool) {
        self.host_window = Some((start_lba, sector_count, read_only));
        self.engine.set_writable(!read_only);
    }

    /// Switch between writable (default; no `VIRTIO_BLK_F_RO`) and read-only mode (card 22.0).
    pub fn set_writable(&mut self, writable: bool) {
        self.engine.set_writable(writable);
    }

    pub fn writable(&self) -> bool {
        self.engine.writable()
    }

    /// Dirty-sector bitset of guest writes since attach / the last clear.
    pub fn dirty(&self) -> &virtio_modern::blk::DirtyBitmap {
        &self.engine.dirty()
    }

    pub fn clear_dirty(&mut self) {
        self.engine.dirty_mut().clear();
    }

    /// True while the legacy PCI INTx line is asserted (guest has not yet read `ISR`).
    pub fn isr_pending(&self) -> bool {
        self.regs.isr_status != 0
    }

    /// The frame-backed image `(ptr, len)`, if any (card 22.1).
    pub fn image(&self) -> Option<(*mut u8, usize)> {
        self.image
    }

    /// Serve `len` bytes at `ptr` read/write instead of the ramdisk.
    ///
    /// # Safety
    /// `ptr..ptr+len` must stay valid and unaliased until this device is dropped.
    pub unsafe fn set_readonly_disk(&mut self, ptr: *mut u8, len: usize) {
        self.image = Some((ptr, len));
    }

    pub fn handle_io(
        &mut self,
        off: u16,
        size: u8,
        is_in: bool,
        val: u32,
        ram: &GuestRam,
    ) -> (u32, Option<u8>) {
        if is_in {
            if (VIRTIO_REG_DEVICE_FEATURES..VIRTIO_REG_DEVICE_FEATURES + 4).contains(&off) {
                // Only a read-only device offers a feature (`VIRTIO_BLK_F_RO`); writable stays 0.
                let f = (self.engine.features() as u32)
                    >> (8 * u32::from(off - VIRTIO_REG_DEVICE_FEATURES));
                let mask = if size >= 4 {
                    u32::MAX
                } else {
                    (1u32 << (8 * u32::from(size))) - 1
                };
                return (f & mask, None);
            }
            let sectors = if let Some((_, s, _)) = self.host_window {
                s
            } else {
                self.image
                    .map_or(DISK_SECTORS, |(_, l)| (l / SECTOR_SIZE) as u64)
            };
            let cfg = sectors.to_le_bytes();
            return (self.regs.read(off, size, &cfg), None);
        }
        match self.regs.write(off, val, ram) {
            Some(0) => (0, self.process_req(ram)),
            _ => (0, None),
        }
    }

    fn process_req(&mut self, ram: &GuestRam) -> Option<u8> {
        if let Some((base, sectors, read_only)) = self.host_window {
            let vq = self.regs.queues[0].as_mut()?;
            let mut done = false;
            let mut tmp = [0u8; 4096];
            for _ in 0..=QUEUE_SIZE {
                let Some(chain) = next_chain(vq, ram) else {
                    break;
                };
                let (status, written) = Self::serve_window_chain(
                    base,
                    sectors,
                    read_only,
                    &mut self.engine,
                    ram,
                    &chain.segs,
                    &mut tmp,
                );
                let ok = chain.segs.last().is_some_and(|&(addr, len, writable)| {
                    writable && len >= 1 && ram.write(addr, &[status]).is_some()
                });
                let written = if ok { written.saturating_add(1) } else { 0 };
                if vq.push_used(ram, chain.head, written).is_some() {
                    done = true;
                }
            }
            return if done {
                self.regs.isr_status |= 1;
                Some(BLK_IRQ)
            } else {
                None
            };
        }
        let disk: &mut [u8] = match self.image {
            // SAFETY: guaranteed by `set_readonly_disk`'s contract.
            Some((ptr, len)) => unsafe { core::slice::from_raw_parts_mut(ptr, len) },
            None => self
                .disk
                .get_or_insert_with(|| vec![0u8; DISK_BYTES].into_boxed_slice()),
        };
        let vq = self.regs.queues[0].as_mut()?;
        let mut done = false;
        for _ in 0..=QUEUE_SIZE {
            let Some(chain) = next_chain(vq, ram) else {
                break;
            };
            let (status, written) = self.engine.serve(disk, ram, &chain.segs);
            // The status byte is the last descriptor of the chain.
            let ok = chain.segs.last().is_some_and(|&(addr, len, writable)| {
                writable && len >= 1 && ram.write(addr, &[status]).is_some()
            });
            let written = if ok { written.saturating_add(1) } else { 0 };
            if vq.push_used(ram, chain.head, written).is_some() {
                done = true;
            }
        }
        if done {
            self.regs.isr_status |= 1;
            Some(BLK_IRQ)
        } else {
            None
        }
    }

    fn serve_window_chain(
        base: u64,
        sectors: u64,
        read_only: bool,
        engine: &mut BlkEngine,
        ram: &GuestRam,
        segs: &[(u64, u32, bool)],
        tmp: &mut [u8; 4096],
    ) -> (u8, u32) {
        const S_OK: u8 = 0;
        const S_IOERR: u8 = 1;
        const S_UNSUPP: u8 = 2;
        if segs.len() < 2 {
            return (S_IOERR, 0);
        }
        let (_, status_len, status_w) = segs[segs.len() - 1];
        if !status_w || status_len < 1 {
            return (S_IOERR, 0);
        }
        let (hdr_addr, hdr_len, hdr_w) = segs[0];
        if hdr_w || hdr_len < 16 {
            return (S_IOERR, 0);
        }
        let mut hdr = [0u8; 16];
        if ram.read(hdr_addr, &mut hdr).is_none() {
            return (S_IOERR, 0);
        }
        let req_type = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let mut sector = u64::from_le_bytes([
            hdr[8], hdr[9], hdr[10], hdr[11], hdr[12], hdr[13], hdr[14], hdr[15],
        ]);
        match req_type {
            0 => {
                // VIRTIO_BLK_T_IN (bounded read from [base, base + sectors)).
                let mut written = 0u32;
                for &(addr, len, writable) in &segs[1..segs.len() - 1] {
                    let len_usize = len as usize;
                    if !writable || len_usize % SECTOR_SIZE != 0 {
                        return (S_IOERR, written);
                    }
                    let mut off = 0usize;
                    while off < len_usize {
                        let chunk = (len_usize - off).min(tmp.len());
                        let n_sec = (chunk / SECTOR_SIZE) as u64;
                        if sector.checked_add(n_sec).is_none_or(|end| end > sectors) {
                            return (S_IOERR, written);
                        }
                        let Some(lba) = base.checked_add(sector) else {
                            return (S_IOERR, written);
                        };
                        let Some(dst_gpa) = addr.checked_add(off as u64) else {
                            return (S_IOERR, written);
                        };
                        let Some(next_written) = written.checked_add(chunk as u32) else {
                            return (S_IOERR, written);
                        };
                        if crate::host_blk::read(lba, &mut tmp[..chunk]).is_err() {
                            return (S_IOERR, written);
                        }
                        if ram.write(dst_gpa, &tmp[..chunk]).is_none() {
                            return (S_IOERR, written);
                        }
                        sector += n_sec;
                        off += chunk;
                        written = next_written;
                    }
                }
                (S_OK, written)
            }
            1 => {
                // VIRTIO_BLK_T_OUT (strictly refused when RO; bounded write when RW).
                if read_only {
                    arch_x86_64::serial_println!(
                        "[virtio-blk] blocked write on RO catalog window base={} sector={}",
                        base,
                        sector
                    );
                    return (S_IOERR, 0);
                }
                let mut written = 0u32;
                for &(addr, len, writable) in &segs[1..segs.len() - 1] {
                    let len_usize = len as usize;
                    if writable || len_usize % SECTOR_SIZE != 0 {
                        return (S_IOERR, written);
                    }
                    let mut off = 0usize;
                    while off < len_usize {
                        let chunk = (len_usize - off).min(tmp.len());
                        let n_sec = (chunk / SECTOR_SIZE) as u64;
                        if sector.checked_add(n_sec).is_none_or(|end| end > sectors) {
                            return (S_IOERR, written);
                        }
                        let Some(lba) = base.checked_add(sector) else {
                            return (S_IOERR, written);
                        };
                        let Some(src_gpa) = addr.checked_add(off as u64) else {
                            return (S_IOERR, written);
                        };
                        let Some(next_written) = written.checked_add(chunk as u32) else {
                            return (S_IOERR, written);
                        };
                        if ram.read(src_gpa, &mut tmp[..chunk]).is_none() {
                            return (S_IOERR, written);
                        }
                        if crate::host_blk::write(lba, &tmp[..chunk]).is_err() {
                            return (S_IOERR, written);
                        }
                        engine.dirty_mut().mark(sector, n_sec);
                        sector += n_sec;
                        off += chunk;
                        written = next_written;
                    }
                }
                (S_OK, written)
            }
            4 => {
                // VIRTIO_BLK_T_FLUSH.
                if read_only {
                    (S_UNSUPP, 0)
                } else {
                    crate::host_blk::flush().map_or((S_IOERR, 0), |_| (S_OK, 0))
                }
            }
            _ => (S_UNSUPP, 0),
        }
    }
}

impl BlkMem for GuestRam<'_> {
    fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()> {
        GuestRam::read(self, gpa, out)
    }
    fn write(&self, gpa: u64, data: &[u8]) -> Option<()> {
        GuestRam::write(self, gpa, data)
    }
}

/// Host CID (virtio-vsock spec 5.10.2): the echo service lives here.
pub const VSOCK_HOST_CID: u64 = 2;
/// Host vsock port for per-domain isolated clipboard staging (`PUT <bytes>` / `GET`, card 27.1).
const VSOCK_PORT_CLIPBOARD: u32 = 1235;
/// Host vsock port for per-domain `dom0`-brokered file transfer (`PUT <path>\n<bytes>` / `GET`, card 27.2).
const VSOCK_PORT_FILEXFER: u32 = 1236;
/// CID reported to the guest in the device config space.
pub const VSOCK_GUEST_CID: u64 = 3;
/// Receive buffer space advertised to the guest (`buf_alloc`).
const VSOCK_BUF_ALLOC: u32 = 64 * 1024;
/// Packet header size and largest TX/RX payload per virtio-vsock packet.
const VSOCK_HDR: usize = 44;
/// Linux `virtio_vsock` posts 4096-byte RX buffers, so host->guest packets stay <= 4044 B total.
const VSOCK_MAX_RX_PAYLOAD: usize = 4000;
/// Guest->host TX packets can carry up to a full 64 KiB `PUT64` / `PUTS` frame.
const VSOCK_MAX_TX_PAYLOAD: usize = hv_abi::CLIPBOARD_STAGING_MAX + 64;
/// Backlog of host->guest packets waiting for an RX buffer (further packets are dropped).
const VSOCK_MAX_PENDING: usize = 48;
const VSOCK_TYPE_STREAM: u16 = 1;
const VSOCK_OP_REQUEST: u16 = 1;
const VSOCK_OP_RESPONSE: u16 = 2;
const VSOCK_OP_RST: u16 = 3;
const VSOCK_OP_SHUTDOWN: u16 = 4;
const VSOCK_OP_RW: u16 = 5;
const VSOCK_OP_CREDIT_UPDATE: u16 = 6;
const VSOCK_OP_CREDIT_REQUEST: u16 = 7;

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn le64(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

/// Legacy `virtio-vsock`: queue 0 = RX, 1 = TX, 2 = event (never used). The host side is a
/// stateless echo service on CID 2: `REQUEST` -> `RESPONSE`, `RW` -> the same payload back,
/// `CREDIT_REQUEST` -> `CREDIT_UPDATE`, anything else -> `RST`.
pub struct VirtioVsock {
    regs: Regs<3>,
    /// Host->guest packets (header + payload) waiting for a guest RX buffer.
    pending: VecDeque<Vec<u8>>,
    /// Payload bytes received from the guest (the host's `fwd_cnt`).
    fwd_cnt: u32,
    /// Per-domain local clipboard staged by this guest (`PUT`/`PUT64` on vsock port 1235).
    pub clip_out: Vec<u8>,
    /// Expected total bytes when reassembling a multi-packet `PUT64` clipboard write.
    clip_rx_expect: usize,
    /// Per-domain paste buffer written exclusively by `dom0` (`Hc::DomClipboard` `CLIP_PUSH`).
    pub clip_in: Vec<u8>,
    /// Saved vsock request header for a parked guest `hvos-xclip` `WAIT` listener (Batch 53).
    clip_wait_hdr: Option<[u8; VSOCK_HDR]>,
    /// Set to `true` when the guest completes a `CLIP_REQ_PULL` grab (`PUT64` or `GRAB_EMPTY`).
    pub clip_pull_done: bool,
    /// Per-domain exported file staging buffer (`PUT`/`PUTS` on vsock port 1236).
    pub xfer_out: Vec<u8>,
    /// Expected total bytes when reassembling a multi-packet `PUTS` file-transfer chunk.
    xfer_rx_expect: usize,
    /// Per-domain incoming file buffer written exclusively by `dom0` (`Hc::DomFileXfer` `XFER_PUSH`).
    pub xfer_in: Vec<u8>,
}

impl VirtioVsock {
    pub const fn new() -> Self {
        Self {
            regs: Regs::new(),
            pending: VecDeque::new(),
            fwd_cnt: 0,
            clip_out: Vec::new(),
            clip_rx_expect: 0,
            clip_in: Vec::new(),
            clip_wait_hdr: None,
            clip_pull_done: false,
            xfer_out: Vec::new(),
            xfer_rx_expect: 0,
            xfer_in: Vec::new(),
        }
    }

    /// Port I/O at `off` (0..0x40). Returns the IN result and the IRQ to assert, if any.
    pub fn handle_io(
        &mut self,
        off: u16,
        size: u8,
        is_in: bool,
        val: u32,
        ram: &GuestRam,
    ) -> (u32, Option<u8>) {
        if is_in {
            // Device config: the guest CID as a little-endian u64.
            let cfg = VSOCK_GUEST_CID.to_le_bytes();
            return (self.regs.read(off, size, &cfg), None);
        }
        let was_reset = off == VIRTIO_REG_DEVICE_STATUS && val as u8 == 0;
        let queue = self.regs.write(off, val, ram);
        if was_reset {
            self.pending.clear();
            self.fwd_cnt = 0;
            self.clip_wait_hdr = None;
            self.clip_pull_done = false;
        }
        let mut raised = false;
        match queue {
            Some(1) => raised |= self.process_tx(ram),
            Some(0) => {} // new RX buffers: flushed below
            _ => return (0, None),
        }
        raised |= self.flush_rx(ram);
        if raised {
            self.regs.isr_status |= 1;
            (0, Some(VSOCK_IRQ))
        } else {
            (0, None)
        }
    }

    /// Build one host->guest packet answering `req` (the guest's header).
    fn reply(&self, req: &[u8], op: u16, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0u8; VSOCK_HDR];
        p[0..8].copy_from_slice(&VSOCK_HOST_CID.to_le_bytes());
        p[8..16].copy_from_slice(&req[0..8]); // dst = the request's src
        p[16..20].copy_from_slice(&req[20..24]); // src_port = the request's dst_port
        p[20..24].copy_from_slice(&req[16..20]); // dst_port = the request's src_port
        p[24..28].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        p[28..30].copy_from_slice(&VSOCK_TYPE_STREAM.to_le_bytes());
        p[30..32].copy_from_slice(&op.to_le_bytes());
        p[36..40].copy_from_slice(&VSOCK_BUF_ALLOC.to_le_bytes());
        p[40..44].copy_from_slice(&self.fwd_cnt.to_le_bytes());
        p.extend_from_slice(payload);
        p
    }

    fn queue_reply(&mut self, req: &[u8], op: u16, payload: &[u8]) {
        if self.pending.len() < VSOCK_MAX_PENDING {
            let p = self.reply(req, op, payload);
            self.pending.push_back(p);
        }
    }

    /// Consume guest TX packets and run the echo service. True when a chain was completed.
    fn process_tx(&mut self, ram: &GuestRam) -> bool {
        let mut done = false;
        loop {
            let Some(vq) = self.regs.queues[1].as_mut() else {
                return done;
            };
            let Some(chain) = next_chain(vq, ram) else {
                return done;
            };
            // Header and payload may sit in separate device-readable descriptors.
            let mut pkt: Vec<u8> = Vec::new();
            for &(addr, len, writable) in &chain.segs {
                let want = (len as usize).min(VSOCK_HDR + VSOCK_MAX_TX_PAYLOAD - pkt.len());
                if writable || want == 0 {
                    continue;
                }
                let at = pkt.len();
                pkt.resize(at + want, 0);
                if ram.read(addr, &mut pkt[at..]).is_none() {
                    pkt.truncate(at);
                }
            }
            if pkt.len() >= VSOCK_HDR {
                self.serve_packet(&pkt);
            }
            if let Some(vq) = self.regs.queues[1].as_mut()
                && vq.push_used(ram, chain.head, 0).is_some()
            {
                done = true;
            }
        }
    }

    fn serve_packet(&mut self, pkt: &[u8]) {
        let hdr = &pkt[..VSOCK_HDR];
        let op = le16(hdr, 30);
        if le16(hdr, 28) != VSOCK_TYPE_STREAM || le64(hdr, 8) != VSOCK_HOST_CID {
            if op != VSOCK_OP_RST {
                self.queue_reply(hdr, VSOCK_OP_RST, &[]);
            }
            return;
        }
        match op {
            VSOCK_OP_REQUEST => {
                self.fwd_cnt = 0;
                self.clip_rx_expect = 0;
                self.xfer_rx_expect = 0;
                self.queue_reply(hdr, VSOCK_OP_RESPONSE, &[]);
            }
            VSOCK_OP_RW => {
                let n = (le32(hdr, 24) as usize).min(pkt.len() - VSOCK_HDR);
                self.fwd_cnt = self.fwd_cnt.wrapping_add(n as u32);
                let data = &pkt[VSOCK_HDR..VSOCK_HDR + n];
                let dst_port = le32(hdr, 20);
                if dst_port == VSOCK_PORT_CLIPBOARD {
                    if self.clip_rx_expect > 0 {
                        let rem = self.clip_rx_expect.saturating_sub(self.clip_out.len());
                        let take = data.len().min(rem);
                        self.clip_out.extend_from_slice(&data[..take]);
                        if self.clip_out.len() >= self.clip_rx_expect {
                            self.clip_rx_expect = 0;
                            self.clip_pull_done = true;
                            self.queue_reply(hdr, VSOCK_OP_RW, b"OK\n");
                        }
                    } else if data.starts_with(b"WAIT") {
                        let mut saved = [0u8; VSOCK_HDR];
                        saved.copy_from_slice(hdr);
                        self.clip_wait_hdr = Some(saved);
                    } else if data.starts_with(b"GRAB_EMPTY") {
                        self.clip_pull_done = true;
                        self.queue_reply(hdr, VSOCK_OP_RW, b"OK\n");
                    } else if data.len() >= 10 && data.starts_with(b"PUT64 ") {
                        let want =
                            u32::from_le_bytes([data[6], data[7], data[8], data[9]]) as usize;
                        if want > hv_abi::CLIPBOARD_STAGING_MAX {
                            self.queue_reply(hdr, VSOCK_OP_RW, b"ERR\n");
                        } else {
                            self.clip_out.fill(0);
                            self.clip_out.clear();
                            let body = &data[10..];
                            let take = body.len().min(want);
                            self.clip_out.extend_from_slice(&body[..take]);
                            if self.clip_out.len() >= want {
                                self.clip_rx_expect = 0;
                                self.clip_pull_done = true;
                                self.queue_reply(hdr, VSOCK_OP_RW, b"OK\n");
                            } else {
                                self.clip_rx_expect = want;
                            }
                        }
                    } else if data.starts_with(b"PUT ") {
                        let body = &data[4..];
                        let take = body.len().min(hv_abi::CLIPBOARD_STAGING_MAX);
                        self.clip_out.fill(0);
                        self.clip_out.clear();
                        self.clip_out.extend_from_slice(&body[..take]);
                        self.clip_pull_done = true;
                        self.queue_reply(hdr, VSOCK_OP_RW, b"OK\n");
                    } else if data.starts_with(b"GET64") {
                        let len = self.clip_in.len().min(hv_abi::CLIPBOARD_STAGING_MAX);
                        let mut resp = Vec::with_capacity(4 + len);
                        resp.extend_from_slice(&(len as u32).to_le_bytes());
                        resp.extend_from_slice(&self.clip_in[..len]);
                        self.clip_in.fill(0);
                        self.clip_in.clear();
                        for chunk in resp.chunks(VSOCK_MAX_RX_PAYLOAD) {
                            self.queue_reply(hdr, VSOCK_OP_RW, chunk);
                        }
                        resp.fill(0);
                    } else if data.starts_with(b"GET") {
                        let len = self.clip_in.len().min(hv_abi::CLIPBOARD_MAX) as u16;
                        let mut resp = Vec::with_capacity(2 + usize::from(len));
                        resp.extend_from_slice(&len.to_le_bytes());
                        resp.extend_from_slice(&self.clip_in[..usize::from(len)]);
                        self.clip_in.fill(0);
                        self.clip_in.clear();
                        self.queue_reply(hdr, VSOCK_OP_RW, &resp);
                        resp.fill(0);
                    } else {
                        self.queue_reply(hdr, VSOCK_OP_RW, b"ERR\n");
                    }
                } else if dst_port == VSOCK_PORT_FILEXFER {
                    if self.xfer_rx_expect > 0 {
                        let rem = self.xfer_rx_expect.saturating_sub(self.xfer_out.len());
                        let take = data.len().min(rem);
                        self.xfer_out.extend_from_slice(&data[..take]);
                        if self.xfer_out.len() >= self.xfer_rx_expect {
                            self.xfer_rx_expect = 0;
                            self.queue_reply(hdr, VSOCK_OP_RW, b"OK\n");
                        }
                    } else if data.len() >= 9 && data.starts_with(b"PUTS ") {
                        let want =
                            u32::from_le_bytes([data[5], data[6], data[7], data[8]]) as usize;
                        if want > hv_abi::FILE_XFER_MAX {
                            self.queue_reply(hdr, VSOCK_OP_RW, b"ERR\n");
                        } else {
                            self.xfer_out.fill(0);
                            self.xfer_out.clear();
                            let body = &data[9..];
                            let take = body.len().min(want);
                            self.xfer_out.extend_from_slice(&body[..take]);
                            if self.xfer_out.len() >= want {
                                self.xfer_rx_expect = 0;
                                self.queue_reply(hdr, VSOCK_OP_RW, b"OK\n");
                            } else {
                                self.xfer_rx_expect = want;
                            }
                        }
                    } else if data.starts_with(b"PUT ") {
                        let body = &data[4..];
                        let take = body.len().min(hv_abi::FILE_XFER_MAX);
                        self.xfer_out.fill(0);
                        self.xfer_out.clear();
                        self.xfer_out.extend_from_slice(&body[..take]);
                        self.queue_reply(hdr, VSOCK_OP_RW, b"OK\n");
                    } else if data.starts_with(b"GET") {
                        let len = self.xfer_in.len().min(hv_abi::FILE_XFER_MAX);
                        let mut resp = Vec::with_capacity(4 + len);
                        resp.extend_from_slice(&(len as u32).to_le_bytes());
                        resp.extend_from_slice(&self.xfer_in[..len]);
                        self.xfer_in.fill(0);
                        self.xfer_in.clear();
                        for chunk in resp.chunks(VSOCK_MAX_RX_PAYLOAD) {
                            self.queue_reply(hdr, VSOCK_OP_RW, chunk);
                        }
                        resp.fill(0);
                    } else {
                        self.queue_reply(hdr, VSOCK_OP_RW, b"ERR\n");
                    }
                } else {
                    self.queue_reply(hdr, VSOCK_OP_RW, data);
                }
            }
            VSOCK_OP_CREDIT_REQUEST => self.queue_reply(hdr, VSOCK_OP_CREDIT_UPDATE, &[]),
            VSOCK_OP_SHUTDOWN => {
                if let Some(ref w) = self.clip_wait_hdr
                    && w[16..20] == hdr[16..20]
                    && w[20..24] == hdr[20..24]
                {
                    self.clip_wait_hdr = None;
                }
                self.queue_reply(hdr, VSOCK_OP_RST, &[]);
            }
            VSOCK_OP_CREDIT_UPDATE => {}
            VSOCK_OP_RST => {
                if let Some(ref w) = self.clip_wait_hdr
                    && w[16..20] == hdr[16..20]
                    && w[20..24] == hdr[20..24]
                {
                    self.clip_wait_hdr = None;
                }
            }
            _ => self.queue_reply(hdr, VSOCK_OP_RST, &[]),
        }
    }

    /// Move pending host->guest packets into guest RX buffers. True when one was delivered.
    fn flush_rx(&mut self, ram: &GuestRam) -> bool {
        let mut done = false;
        while let Some(front) = self.pending.front() {
            let Some(vq) = self.regs.queues[0].as_mut() else {
                break;
            };
            let Some(chain) = next_chain(vq, ram) else {
                break;
            };
            let cap: u64 = chain.segs.iter().filter(|s| s.2).map(|s| s.1 as u64).sum();
            let mut written = 0u32;
            if front.len() as u64 <= cap {
                let mut off = 0usize;
                for &(addr, len, writable) in &chain.segs {
                    if !writable || off >= front.len() {
                        continue;
                    }
                    let n = (len as usize).min(front.len() - off);
                    if ram.write(addr, &front[off..off + n]).is_none() {
                        break;
                    }
                    off += n;
                }
                if off == front.len() {
                    written = off as u32;
                }
            }
            // An oversized or unwritable packet is dropped; the buffer is returned unused.
            if vq.push_used(ram, chain.head, written).is_some() && written != 0 {
                done = true;
            }
            self.pending.pop_front();
        }
        done
    }

    /// Wake a parked guest `hvos-xclip` `WAIT` listener on port 1235 with a command (`GRAB\n`,
    /// `LOAD\n`, or `WIPE\n`). Returns `(signaled, raise_irq)` (Batch 53).
    pub fn notify_clip_cmd(&mut self, cmd: &[u8], ram: &GuestRam) -> (bool, bool) {
        let Some(hdr) = self.clip_wait_hdr.take() else {
            return (false, false);
        };
        if cmd == b"GRAB\n" {
            self.clip_pull_done = false;
        }
        self.queue_reply(&hdr, VSOCK_OP_RW, cmd);
        let raised = self.flush_rx(ram);
        if raised {
            self.regs.isr_status |= 1;
        }
        (true, raised)
    }

    /// Zeroize and clear per-domain vsock clipboard buffers (Batch 53).
    pub fn clear_clip_buffers(&mut self) {
        self.clip_out.fill(0);
        self.clip_out.clear();
        self.clip_rx_expect = 0;
        self.clip_in.fill(0);
        self.clip_in.clear();
        self.clip_pull_done = false;
    }
}

/// virtio-gpu control queue (queue 0) and cursor queue (queue 1).
const GPU_CTRLQ: usize = 0;
const GPU_CURSORQ: usize = 1;

/// Modern (VirtIO 1.0) `virtio-gpu` behind the MMIO BAR4 window (`virtio_modern` layout).
/// Every register access arrives as a decoded `#NPF`; queue work runs inside the notify write.
pub struct VirtioGpu {
    cfg: CommonCfg<2>,
    isr: u8,
    queues: [Option<SplitVirtqueue>; 2],
    /// 2D resources, scanout and flush statistics (15.1).
    pub g2d: Gpu2d,
    /// Scanout size advertised by `GET_DISPLAY_INFO` (card 23.0; default 1280x800).
    display: (u32, u32),
    /// Host TSC of the most recent synchronous host-FB blit, used to coalesce rapid >60 Hz
    /// video/animation flush bursts into `g2d.dirty` so `HidBridge` and `pump_net_async` are
    /// never starved by 4K 3x WC VRAM copies.
    last_blit_tsc: u64,
}

impl VirtioGpu {
    pub const fn new() -> Self {
        Self {
            cfg: CommonCfg::new(vm::VIRTIO_F_VERSION_1),
            isr: 0,
            queues: [const { None }; 2],
            g2d: Gpu2d::new(),
            display: (gpu::DISPLAY_WIDTH, gpu::DISPLAY_HEIGHT),
            last_blit_tsc: 0,
        }
    }

    /// Configure the advertised scanout size; false (unchanged) when out of bounds.
    pub fn set_display(&mut self, w: u32, h: u32) -> bool {
        if !gpu::mode_is_valid(w, h) {
            return false;
        }
        self.display = (w, h);
        true
    }

    fn reset(&mut self) {
        self.cfg.reset();
        self.isr = 0;
        self.queues = [const { None }; 2];
        self.g2d.reset();
        self.last_blit_tsc = 0;
    }

    /// Read `size` bytes at BAR offset `off`.
    pub fn mmio_read(&mut self, off: u32, size: u8) -> u32 {
        let mut out = 0u32;
        match off {
            vm::COMMON_OFF..=0x0FFF => out = self.cfg.read(off - vm::COMMON_OFF, size),
            vm::ISR_OFF..=0x1FFF => {
                // Reading the ISR byte returns and clears it.
                if off == vm::ISR_OFF {
                    out = self.isr as u32;
                    self.isr = 0;
                }
            }
            vm::DEVICE_OFF..=0x2FFF => {
                for i in 0..size as u32 {
                    out |= (gpu::config_byte(off - vm::DEVICE_OFF + i) as u32) << (8 * i);
                }
            }
            _ => {}
        }
        out
    }

    /// Write `size` bytes at BAR offset `off`. Returns the vector to raise when a queue
    /// completed work.
    pub fn mmio_write(&mut self, off: u32, size: u8, val: u32, ram: &GuestRam) -> Option<u8> {
        match off {
            vm::COMMON_OFF..=0x0FFF => {
                match self.cfg.write(off - vm::COMMON_OFF, size, val) {
                    Event::None => {}
                    Event::Reset => self.reset(),
                    Event::QueueEnable(q) => {
                        let c = self.cfg.queues[q as usize];
                        match SplitVirtqueue::new_modern(c.size, c.desc, c.avail, c.used, ram) {
                            Some(vq) => self.queues[q as usize] = Some(vq),
                            None => self.cfg.clear_enable(q),
                        }
                    }
                }
                None
            }
            vm::NOTIFY_OFF..=0x3FFF => {
                let q = ((off - vm::NOTIFY_OFF) / vm::NOTIFY_MULT) as usize;
                let raised = match q {
                    GPU_CTRLQ => self.process_ctrl(ram),
                    GPU_CURSORQ => self.process_cursor(ram),
                    _ => false,
                };
                if raised {
                    self.isr |= 1;
                    Some(GPU_IRQ)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Answer every pending control command. True when at least one chain completed.
    fn process_ctrl(&mut self, ram: &GuestRam) -> bool {
        let Some(vq) = self.queues[GPU_CTRLQ].as_mut() else {
            return false;
        };
        let mut done = false;
        let mut blitted_this_kick = 0u32;
        let mut processed = 0usize;
        while processed < 64
            && let Some(chain) = next_chain(vq, ram)
        {
            processed += 1;
            // Concatenate the device-readable segments (header + payload, bounded; the
            // largest legal request is ATTACH_BACKING with `MAX_BACKING_ENTRIES` entries).
            let mut req: Vec<u8> = Vec::new();
            for &(addr, len, writable) in &chain.segs {
                if writable {
                    continue;
                }
                let n = (len as usize).min(gpu2d::MAX_REQ_LEN - req.len());
                let at = req.len();
                if n == 0 || req.try_reserve(n).is_err() {
                    break;
                }
                req.resize(at + n, 0);
                if ram.read(addr, &mut req[at..]).is_none() {
                    req.truncate(at);
                    break;
                }
            }
            let mut resp = [0u8; gpu::DISPLAY_INFO_LEN];
            let before_flush = self.g2d.stats.flushes;
            let tiled_before = self.g2d.stats.tiled_px;
            let g2d = &mut self.g2d;
            let cmd_ty = if req.len() >= gpu::HDR_LEN {
                u32::from_le_bytes([req[0], req[1], req[2], req[3]])
            } else {
                0
            };
            let is_info = cmd_ty == gpu::CMD_GET_DISPLAY_INFO;
            let is_flush = cmd_ty == gpu2d::CMD_RESOURCE_FLUSH;
            let (dw, dh) = self.display;
            let now_tsc = if is_flush {
                arch_x86_64::cpu::rdtsc()
            } else {
                0
            };
            // Cap synchronous host-FB blits to ~60 Hz (16 ms) after the initial 32 boot/test
            // flushes so rapid 720p30/60 video or WebRender bursts coalesce into `g2d.dirty`
            // without starving `HidBridge::pump_host` or `pump_net_async`.
            let min_blit_gap = u64::from(crate::cpuid::tsc_khz().max(100_000)).saturating_mul(16);
            let paced_coalesce = is_flush
                && g2d.stats.flushes >= 32
                && self.last_blit_tsc != 0
                && now_tsc.saturating_sub(self.last_blit_tsc) < min_blit_gap;
            let rlen = if is_info {
                gpu::handle_ctrl_sized(&req, &mut resp, dw, dh)
            } else if is_flush && (blitted_this_kick >= 1 || paced_coalesce) {
                // Coalesce burst flushes within a single notify or within the 16 ms (~60 Hz)
                // frame budget into `g2d.dirty`; the compositor drains the coalesced dirty-rect
                // union on its tick.
                g2d.coalesce_flush(&req, &mut resp)
            } else if gpu2d::ctrl_uses_host_fb(cmd_ty) {
                blitted_this_kick += 1;
                if is_flush {
                    self.last_blit_tsc = now_tsc;
                }
                crate::fb::yield_to_graphics();
                // Card 47.1: the pixel copy runs with host interrupts enabled so the LAPIC
                // timer is not masked across a full-viewport blit. Only this domain's
                // `DevLock::Gpu` (plain spin lock) and the fb `CURSOR` lock are held, neither
                // of which is ever taken from IRQ context; `CURSOR` serializes the copy
                // against every other CPU touching the host framebuffer.
                let _irq = HostIrqWindow::open();
                crate::fb::with_host_fb(|fb| g2d.handle_ctrl(&req, ram, fb, &mut resp))
            } else {
                // CREATE/UNREF/SET_SCANOUT/TRANSFER/ATTACH/DETACH never touch the host fb:
                // skip the cursor lift/compose and the fb lock entirely (card 47.1).
                g2d.handle_ctrl(&req, ram, None, &mut resp)
            };
            let flushed = self.g2d.stats.flushes != before_flush;
            if flushed && self.g2d.stats.flushes <= 32 {
                let s = &self.g2d.stats;
                arch_x86_64::serial_println!(
                    "[virtio-gpu] scanout flush: flushes={} px={} nonzero={} checksum=0x{:08x}",
                    s.flushes,
                    s.blit_px,
                    s.nonzero_px,
                    s.checksum
                );
            }
            if tiled_before == 0 && self.g2d.stats.tiled_px != 0 {
                let v = &self.g2d.viewport;
                arch_x86_64::serial_println!(
                    "HVOS_COMP_VIEWPORT_OK viewport=({}, {}, {}, {}) border=0x{:08x} px={}",
                    v.x,
                    v.y,
                    v.w,
                    v.h,
                    v.border_argb,
                    self.g2d.stats.tiled_px
                );
            }
            // Scatter the reply over the device-writable segments.
            let mut sent = 0usize;
            for &(addr, len, writable) in &chain.segs {
                if !writable || sent == rlen {
                    continue;
                }
                let n = (len as usize).min(rlen - sent);
                if ram.write(addr, &resp[sent..sent + n]).is_none() {
                    break;
                }
                sent += n;
            }
            if vq.push_used(ram, chain.head, sent as u32).is_some() {
                done = true;
            }
        }
        done
    }

    /// Cursor commands have no reply in 15.0: complete them with length 0.
    fn process_cursor(&mut self, ram: &GuestRam) -> bool {
        let Some(vq) = self.queues[GPU_CURSORQ].as_mut() else {
            return false;
        };
        let mut done = false;
        while let Some(chain) = next_chain(vq, ram) {
            if vq.push_used(ram, chain.head, 0).is_some() {
                done = true;
            }
        }
        done
    }
}

/// Compositor focus: the domain that owns keyboard/pointer input, or `hv_abi::FOCUS_NONE`.
pub static FOCUSED_DOM: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(hv_abi::FOCUS_NONE);

/// True when the compositor lets domain `id` receive virtio-input events.
pub fn input_allowed(id: u32) -> bool {
    input::focus_allows(FOCUSED_DOM.load(core::sync::atomic::Ordering::Relaxed), id)
}

/// virtio-input event queue (queue 0, device -> driver) and status queue (queue 1).
const INPUT_EVENTQ: usize = 0;
const INPUT_STATUSQ: usize = 1;

/// Modern `virtio-input` keyboard behind its own MMIO BAR4 window (same layout as the gpu).
///
/// The synthetic Enter press is queued once per reset, when the guest writes an `EV_LED` event
/// to the status queue (the point where a guest reader has `/dev/input/event0` open: events sent
/// earlier would reach no evdev client). It is delivered into the buffers the driver armed on
/// the event queue; events that find no buffer wait for the next event queue kick.
pub struct VirtioInput {
    cfg: CommonCfg<2>,
    isr: u8,
    queues: [Option<SplitVirtqueue>; 2],
    select: u8,
    subsel: u8,
    /// Events still to be delivered to the driver.
    pending: VecDeque<InputEvent>,
    /// The sequence has been queued since the last reset.
    injected: bool,
    /// Events delivered since the last reset (for the log line).
    pub delivered: u32,
    /// Compositor gate: false while another domain holds the focus (refreshed by the scheduler
    /// before every register write, so a stale value never outlives one access).
    pub allowed: bool,
    /// Bitmask of currently held modifier keys (`LShift=0, RShift=1, LCtrl=2, RCtrl=3, LAlt=4, RAlt=5`)
    /// so focus switches can release stuck modifiers cleanly (card 34.1).
    held_mods: u8,
    /// Dedicated relative pointer function (`00:0B.0`) instead of the keyboard (`00:05.0`):
    /// advertises `EV_REL REL_X/REL_Y/REL_WHEEL` + `EV_KEY BTN_LEFT/RIGHT/MIDDLE` so Linux
    /// registers a second evdev node (`event1`) for Xorg's core pointer.
    pointer: bool,
}

const MOD_CODES: [u16; 6] = [42, 54, 29, 97, 56, 100];

fn mod_bit(code: u16) -> Option<u8> {
    MOD_CODES.iter().position(|&c| c == code).map(|i| 1u8 << i)
}

impl VirtioInput {
    pub const fn new() -> Self {
        Self::with_kind(false)
    }

    /// Dedicated relative pointer virtio-input function (`EV_REL` + mouse buttons).
    pub const fn new_pointer() -> Self {
        Self::with_kind(true)
    }

    const fn with_kind(pointer: bool) -> Self {
        Self {
            cfg: CommonCfg::new(vm::VIRTIO_F_VERSION_1),
            isr: 0,
            queues: [const { None }; 2],
            select: 0,
            subsel: 0,
            pending: VecDeque::new(),
            injected: false,
            delivered: 0,
            allowed: true,
            held_mods: 0,
            pointer,
        }
    }

    fn reset(&mut self) {
        self.cfg.reset();
        self.isr = 0;
        self.queues = [const { None }; 2];
        self.select = 0;
        self.subsel = 0;
        self.pending.clear();
        self.injected = false;
        self.delivered = 0;
        self.held_mods = 0;
    }

    /// Read `size` bytes at BAR offset `off`.
    pub fn mmio_read(&mut self, off: u32, size: u8) -> u32 {
        let mut out = 0u32;
        match off {
            vm::COMMON_OFF..=0x0FFF => out = self.cfg.read(off - vm::COMMON_OFF, size),
            vm::ISR_OFF..=0x1FFF => {
                if off == vm::ISR_OFF {
                    out = self.isr as u32;
                    self.isr = 0;
                }
            }
            vm::DEVICE_OFF..=0x2FFF => {
                for i in 0..size as u32 {
                    let b = if self.pointer {
                        input::pointer_config_byte(
                            self.select,
                            self.subsel,
                            off - vm::DEVICE_OFF + i,
                        )
                    } else {
                        input::config_byte(self.select, self.subsel, off - vm::DEVICE_OFF + i)
                    };
                    out |= (b as u32) << (8 * i);
                }
            }
            _ => {}
        }
        out
    }

    /// Write `size` bytes at BAR offset `off`. Returns the vector to raise when a queue
    /// completed work.
    pub fn mmio_write(&mut self, off: u32, size: u8, val: u32, ram: &GuestRam) -> Option<u8> {
        match off {
            vm::COMMON_OFF..=0x0FFF => {
                match self.cfg.write(off - vm::COMMON_OFF, size, val) {
                    Event::None => {}
                    Event::Reset => self.reset(),
                    Event::QueueEnable(q) => {
                        let c = self.cfg.queues[q as usize];
                        match SplitVirtqueue::new_modern(c.size, c.desc, c.avail, c.used, ram) {
                            Some(vq) => self.queues[q as usize] = Some(vq),
                            None => self.cfg.clear_enable(q),
                        }
                    }
                }
                None
            }
            vm::DEVICE_OFF..=0x2FFF => {
                // Only `select` (byte 0) and `subsel` (byte 1) are writable.
                for i in 0..size as u32 {
                    let b = (val >> (8 * i)) as u8;
                    match off - vm::DEVICE_OFF + i {
                        0 => self.select = b,
                        1 => self.subsel = b,
                        _ => {}
                    }
                }
                None
            }
            vm::NOTIFY_OFF..=0x3FFF => {
                let q = ((off - vm::NOTIFY_OFF) / vm::NOTIFY_MULT) as usize;
                if q == INPUT_STATUSQ {
                    self.process_status(ram);
                }
                if q > INPUT_STATUSQ {
                    return None;
                }
                if self.deliver(ram) {
                    self.isr |= 1;
                    Some(INPUT_IRQ)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Consume the status queue; the first `EV_LED` event queues the Enter sequence.
    fn process_status(&mut self, ram: &GuestRam) {
        let Some(vq) = self.queues[INPUT_STATUSQ].as_mut() else {
            return;
        };
        while let Some(chain) = next_chain(vq, ram) {
            for &(addr, len, writable) in &chain.segs {
                let mut b = [0u8; input::EVENT_LEN];
                if writable || (len as usize) < b.len() || ram.read(addr, &mut b).is_none() {
                    continue;
                }
                if let Some(ev) = InputEvent::from_bytes(&b)
                    && !self.pointer
                    && ev.ty == input::EV_LED
                    && !self.injected
                    && self.allowed
                {
                    self.injected = true;
                    self.pending.extend(input::ENTER_SEQUENCE);
                }
            }
            let _ = vq.push_used(ram, chain.head, 0);
        }
    }

    /// Compositor injection: queue `evs` and deliver them into armed event queue buffers.
    /// Returns true when at least one event reached the driver (the caller raises the vIRQ).
    pub fn inject(&mut self, evs: &[InputEvent], ram: &GuestRam) -> bool {
        for ev in evs {
            if ev.ty == virtio_modern::input::EV_KEY
                && let Some(bit) = mod_bit(ev.code)
            {
                if ev.value != 0 {
                    self.held_mods |= bit;
                } else {
                    self.held_mods &= !bit;
                }
            }
        }
        self.pending.extend(evs.iter().copied());
        let done = self.deliver(ram);
        if done {
            self.isr |= 1;
        }
        done
    }

    /// Release any currently held modifier keys (`Shift`/`Ctrl`/`Alt` -> `value = 0`) so a
    /// focus switch or compositor shortcut never leaves a stuck modifier in `Xorg` (card 34.1).
    pub fn release_modifiers(&mut self, ram: &GuestRam) -> bool {
        let mask = self.held_mods;
        if mask == 0 {
            return false;
        }
        self.held_mods = 0;
        let mut released = false;
        for (i, &code) in MOD_CODES.iter().enumerate() {
            if mask & (1u8 << i) != 0 {
                self.pending.push_back(InputEvent {
                    ty: virtio_modern::input::EV_KEY,
                    code,
                    value: 0,
                });
                released = true;
            }
        }
        if !released {
            return false;
        }
        self.pending.push_back(InputEvent {
            ty: virtio_modern::input::EV_SYN,
            code: virtio_modern::input::SYN_REPORT,
            value: 0,
        });
        let done = self.deliver(ram);
        if done {
            self.isr |= 1;
        }
        done
    }

    /// Move pending events into armed event queue buffers. True when at least one was delivered.
    fn deliver(&mut self, ram: &GuestRam) -> bool {
        let Some(vq) = self.queues[INPUT_EVENTQ].as_mut() else {
            return false;
        };
        let mut done = false;
        while let Some(ev) = self.pending.front().copied() {
            let Some(chain) = next_chain(vq, ram) else {
                break; // driver has no buffer armed; retry on the next kick
            };
            let bytes = ev.to_bytes();
            let mut written = 0u32;
            for &(addr, len, writable) in &chain.segs {
                if writable && len as usize >= bytes.len() && ram.write(addr, &bytes).is_some() {
                    written = bytes.len() as u32;
                    break;
                }
            }
            if vq.push_used(ram, chain.head, written).is_some() && written != 0 {
                done = true;
                self.delivered += 1;
            }
            self.pending.pop_front();
        }
        done
    }
}

/// Most descriptors one virtio-net buffer chain may use (header + frame, even as 1-byte pieces
/// would need more; real drivers use 1-2 for small buffers and up to 19 for big-packet receive).
const NET_MAX_SEGS: usize = 32;

/// Modern `virtio-net` (`1af4:1041`): `rxq` = 0, `txq` = 1, features `VERSION_1 | MAC | STATUS`.
///
/// Frames the guest transmits are stripped of their 12-byte header and parked in a fixed ring
/// for `dom0` (`Hc::DomNetIo` `NET_TX_POP`); frames `dom0` injects wait in a second ring until
/// the guest has a receive buffer, get the header prepended and are copied into it. Neither
/// path allocates: buffers live on the stack, the rings are allocated once on first use.
pub struct VirtioNet {
    cfg: CommonCfg<2>,
    isr: u8,
    queues: [Option<SplitVirtqueue>; 2],
    mac: [u8; 6],
    core: Option<net::NetCore>,
}

impl VirtioNet {
    pub const fn new(dom_id: u32) -> Self {
        Self {
            cfg: CommonCfg::new(net::DEVICE_FEATURES),
            isr: 0,
            queues: [const { None }; 2],
            mac: net::mac_for_domain(dom_id),
            core: None,
        }
    }

    /// The domain's MAC address.
    pub fn mac(&self) -> [u8; 6] {
        self.mac
    }

    /// True when legacy INTx status is still asserted (`isr != 0`) awaiting guest acknowledgement.
    pub fn isr_pending(&self) -> bool {
        self.isr != 0
    }

    fn core(&mut self) -> &mut net::NetCore {
        self.core.get_or_insert_with(net::NetCore::new)
    }

    fn reset(&mut self) {
        self.cfg.reset();
        self.isr = 0;
        self.queues = [const { None }; 2];
        if let Some(c) = self.core.as_mut() {
            c.reset();
        }
    }

    /// Read `size` bytes at BAR offset `off`.
    pub fn mmio_read(&mut self, off: u32, size: u8) -> u32 {
        let mut out = 0u32;
        match off {
            vm::COMMON_OFF..=0x0FFF => out = self.cfg.read(off - vm::COMMON_OFF, size),
            vm::ISR_OFF..=0x1FFF => {
                if off == vm::ISR_OFF {
                    out = self.isr as u32;
                    self.isr = 0;
                }
            }
            vm::DEVICE_OFF..=0x2FFF => {
                for i in 0..size as u32 {
                    let b = net::config_byte(&self.mac, off - vm::DEVICE_OFF + i);
                    out |= (b as u32) << (8 * i);
                }
            }
            _ => {}
        }
        out
    }

    /// Write `size` bytes at BAR offset `off`. Returns the vector to raise when a queue
    /// completed work.
    pub fn mmio_write(&mut self, off: u32, size: u8, val: u32, ram: &GuestRam) -> Option<u8> {
        match off {
            vm::COMMON_OFF..=0x0FFF => {
                match self.cfg.write(off - vm::COMMON_OFF, size, val) {
                    Event::None => {}
                    Event::Reset => self.reset(),
                    Event::QueueEnable(q) => {
                        let c = self.cfg.queues[q as usize];
                        match SplitVirtqueue::new_modern(c.size, c.desc, c.avail, c.used, ram) {
                            Some(vq) => {
                                self.queues[q as usize] = Some(vq);
                                self.core(); // allocate the rings now, not on the first frame
                            }
                            None => self.cfg.clear_enable(q),
                        }
                    }
                }
                None
            }
            vm::NOTIFY_OFF..=0x3FFF => {
                let done = match ((off - vm::NOTIFY_OFF) / vm::NOTIFY_MULT) as usize {
                    net::RXQ => self.service_rx(ram),
                    net::TXQ => self.service_tx(ram),
                    _ => false,
                };
                self.completed(done)
            }
            _ => None,
        }
    }

    /// Record a completion in the ISR and name the vector to raise.
    fn completed(&mut self, done: bool) -> Option<u8> {
        if done {
            self.isr |= 1;
            Some(NET_IRQ)
        } else {
            None
        }
    }

    /// Move transmitted buffers into the TX ring while it has room. True when at least one
    /// chain was completed.
    fn service_tx(&mut self, ram: &GuestRam) -> bool {
        let core = self.core.get_or_insert_with(net::NetCore::new);
        let Some(vq) = self.queues[net::TXQ].as_mut() else {
            return false;
        };
        let mut done = false;
        while !core.tx.is_full() {
            let mut segs = [(0u64, 0u32, false); NET_MAX_SEGS];
            let Some((head, n)) = next_chain_into(vq, ram, &mut segs) else {
                break;
            };
            let mut buf = [0u8; net::BUF_MAX];
            match vm::vring::gather_net_tx(ram, &segs[..n], &mut buf) {
                None => core.stats.tx_dropped += 1,
                Some(len) => {
                    // Malformed frames are counted inside; the ring has room (checked above).
                    let _ = core.guest_transmit(&buf[..len]);
                }
            }
            if vq.push_used(ram, head, 0).is_some() {
                done = true;
            }
        }
        done
    }

    /// Copy pending injected frames into receive buffers the guest armed. True when at least
    /// one buffer was completed.
    fn service_rx(&mut self, ram: &GuestRam) -> bool {
        let core = self.core.get_or_insert_with(net::NetCore::new);
        let Some(vq) = self.queues[net::RXQ].as_mut() else {
            return false;
        };
        let mut done = false;
        loop {
            let mut buf = [0u8; net::BUF_MAX];
            let Some(total) = core.rx_buffer(&mut buf) else {
                break;
            };
            let mut segs = [(0u64, 0u32, false); NET_MAX_SEGS];
            let Some((head, n)) = next_chain_into(vq, ram, &mut segs) else {
                break; // no buffer armed: the frame waits for the next rxq kick
            };
            let written = vm::vring::scatter_net_rx(ram, &segs[..n], &buf[..total]);
            let delivered = written.is_some();
            if vq.push_used(ram, head, written.unwrap_or(0)).is_some() {
                done = true;
            }
            core.rx_complete(delivered);
        }
        done
    }

    /// `NET_TX_POP`: copy the oldest transmitted frame into `out` (at least `FRAME_MAX` bytes).
    /// The flag is true when popping let blocked transmit buffers complete (raise the IRQ).
    pub fn tx_pop(&mut self, out: &mut [u8], ram: &GuestRam) -> (Option<usize>, bool) {
        let n = self.core().tx.pop_into(out);
        let done = n.is_some() && self.service_tx(ram);
        (n, self.completed(done).is_some())
    }

    /// `NET_RX_PUSH`: queue `frame` for the guest and deliver it if a receive buffer is armed.
    /// `Ok(true)` when the guest got a buffer completed (raise the IRQ).
    pub fn rx_push(&mut self, frame: &[u8], ram: &GuestRam) -> Result<bool, FrameError> {
        self.core().host_inject(frame)?;
        let done = self.service_rx(ram);
        Ok(self.completed(done).is_some())
    }

    /// `NET_STATS` snapshot.
    pub fn stats(&self) -> hv_abi::NetStats {
        let c = self.core.as_ref();
        let s = c.map(|c| c.stats).unwrap_or_default();
        hv_abi::NetStats {
            tx_frames: s.tx_frames,
            rx_frames: s.rx_frames,
            tx_bytes: s.tx_bytes,
            rx_bytes: s.rx_bytes,
            rx_dropped: s.rx_dropped,
            tx_dropped: s.tx_dropped,
            tx_queued: c.map_or(0, |c| c.tx.len() as u32),
            rx_queued: c.map_or(0, |c| c.rx.len() as u32),
            status: self.cfg.status() as u32,
            mac: self.mac,
            _pad: [0; 6],
        }
    }
}

/// Secondary read-only legacy `virtio-blk` (`/dev/vdb` on `00:07.0`, BAR0 `0xC0C0`, card 32.0)
/// backed directly by either a dedicated host read-only PCI drive (`gui-rootfs.ext4` /
/// `trixie-rootfs.ext4`) or a read-only `HVOSCAT1` AHCI LBA window (zero RAM copy).
pub struct VirtioBlkRo {
    regs: Regs<1>,
    sectors: u64,
    enabled: bool,
    backing: Option<crate::host_blk::GuiRoBacking>,
}

impl VirtioBlkRo {
    pub const fn new() -> Self {
        Self {
            regs: Regs::new(),
            sectors: 0,
            enabled: false,
            backing: None,
        }
    }

    #[allow(dead_code)]
    pub fn enable(&mut self, sectors: u64) {
        self.enable_with_backing(crate::host_blk::GuiRoBacking::HostGuiPci { sectors });
    }

    pub fn enable_with_backing(&mut self, backing: crate::host_blk::GuiRoBacking) {
        self.sectors = backing.sectors();
        self.enabled = true;
        self.backing = Some(backing);
    }

    /// True while the legacy PCI INTx line is asserted (guest has not yet read `ISR`).
    pub fn isr_pending(&self) -> bool {
        self.enabled && self.regs.isr_status != 0
    }

    pub fn handle_io(
        &mut self,
        off: u16,
        size: u8,
        is_in: bool,
        val: u32,
        ram: &GuestRam,
    ) -> (u32, Option<u8>) {
        if !self.enabled {
            return (if is_in { u32::MAX } else { 0 }, None);
        }
        if is_in {
            if (VIRTIO_REG_DEVICE_FEATURES..VIRTIO_REG_DEVICE_FEATURES + 4).contains(&off) {
                // Always advertise `VIRTIO_BLK_F_RO` (bit 5).
                let f = (1u32 << 5) >> (8 * u32::from(off - VIRTIO_REG_DEVICE_FEATURES));
                let mask = if size >= 4 {
                    u32::MAX
                } else {
                    (1u32 << (8 * u32::from(size))) - 1
                };
                return (f & mask, None);
            }
            let cfg = self.sectors.to_le_bytes();
            return (self.regs.read(off, size, &cfg), None);
        }
        match self.regs.write(off, val, ram) {
            Some(0) => (0, self.process_req(ram)),
            _ => (0, None),
        }
    }

    fn process_req(&mut self, ram: &GuestRam) -> Option<u8> {
        let backing = self.backing?;
        let sectors = self.sectors;
        let vq = self.regs.queues[0].as_mut()?;
        let mut done = false;
        let mut tmp = [0u8; 4096];
        for _ in 0..=QUEUE_SIZE {
            let Some(chain) = next_chain(vq, ram) else {
                break;
            };
            let (status, written) = Self::serve_chain(sectors, backing, ram, &chain.segs, &mut tmp);
            let ok = chain.segs.last().is_some_and(|&(addr, len, writable)| {
                writable && len >= 1 && ram.write(addr, &[status]).is_some()
            });
            let written = if ok { written.saturating_add(1) } else { 0 };
            if vq.push_used(ram, chain.head, written).is_some() {
                done = true;
            }
        }
        if done {
            self.regs.isr_status |= 1;
            Some(BLK2_IRQ)
        } else {
            None
        }
    }

    fn serve_chain(
        sectors: u64,
        backing: crate::host_blk::GuiRoBacking,
        ram: &GuestRam,
        segs: &[(u64, u32, bool)],
        tmp: &mut [u8; 4096],
    ) -> (u8, u32) {
        const S_OK: u8 = 0;
        const S_IOERR: u8 = 1;
        const S_UNSUPP: u8 = 2;
        if segs.len() < 2 {
            return (S_IOERR, 0);
        }
        let (_, status_len, status_w) = segs[segs.len() - 1];
        if !status_w || status_len < 1 {
            return (S_IOERR, 0);
        }
        let (hdr_addr, hdr_len, hdr_w) = segs[0];
        if hdr_w || hdr_len < 16 {
            return (S_IOERR, 0);
        }
        let mut hdr = [0u8; 16];
        if ram.read(hdr_addr, &mut hdr).is_none() {
            return (S_IOERR, 0);
        }
        let req_type = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let mut sector = u64::from_le_bytes([
            hdr[8], hdr[9], hdr[10], hdr[11], hdr[12], hdr[13], hdr[14], hdr[15],
        ]);
        match req_type {
            0 => {
                // VIRTIO_BLK_T_IN
                let mut written = 0u32;
                for &(addr, len, writable) in &segs[1..segs.len() - 1] {
                    let len_usize = len as usize;
                    if !writable || len_usize % SECTOR_SIZE != 0 {
                        return (S_IOERR, written);
                    }
                    let mut off = 0usize;
                    while off < len_usize {
                        let chunk = (len_usize - off).min(tmp.len());
                        let n_sec = (chunk / SECTOR_SIZE) as u64;
                        if sector.checked_add(n_sec).is_none_or(|end| end > sectors) {
                            return (S_IOERR, written);
                        }
                        let Some(dst_gpa) = addr.checked_add(off as u64) else {
                            return (S_IOERR, written);
                        };
                        let Some(next_written) = written.checked_add(chunk as u32) else {
                            return (S_IOERR, written);
                        };
                        let res = match backing {
                            crate::host_blk::GuiRoBacking::HostGuiPci { .. } => {
                                crate::host_blk::gui_read(sector, &mut tmp[..chunk])
                            }
                            crate::host_blk::GuiRoBacking::HostDebianPci { .. } => {
                                crate::host_blk::debian_read(sector, &mut tmp[..chunk])
                            }
                            crate::host_blk::GuiRoBacking::CatalogWindow { start_lba, .. } => {
                                match start_lba.checked_add(sector) {
                                    Some(host_lba) => {
                                        crate::host_blk::read_sectors(host_lba, &mut tmp[..chunk])
                                    }
                                    None => Err(hv_abi::Errno::Inval),
                                }
                            }
                        };
                        if res.is_err() {
                            return (S_IOERR, written);
                        }
                        if ram.write(dst_gpa, &tmp[..chunk]).is_none() {
                            return (S_IOERR, written);
                        }
                        sector += n_sec;
                        off += chunk;
                        written = next_written;
                    }
                }
                (S_OK, written)
            }
            4 => (S_OK, 0),     // VIRTIO_BLK_T_FLUSH (no-op on RO disk)
            1 => (S_IOERR, 0),  // VIRTIO_BLK_T_OUT refused on RO disk
            _ => (S_UNSUPP, 0), // e.g. T_GET_ID
        }
    }
}

/// Writable slice-offset legacy `virtio-blk` (card 41.1) backing a persistent overlay slice —
/// the CoW upperdir (`/dev/vdc` on `00:09.0`) or the `/home` partition (`/dev/vdd` on `00:0A.0`).
/// Like [`VirtioBlkRo`] it is served from the host `persist0` disk ([`crate::host_blk::read`] /
/// [`crate::host_blk::write`]), but at a fixed LBA offset (`slice_start_lba`) and with writes
/// accepted (no `VIRTIO_BLK_F_RO`), so the guest formats and writes the slice directly.
pub struct VirtioBlkSlice {
    regs: Regs<1>,
    /// First `persist0` LBA of the slice (added to every host request sector).
    slice_start_lba: u64,
    /// Slice length in 512-byte sectors (the guest-visible capacity).
    sectors: u64,
    /// Legacy INTx vector raised on completion (`BLK3_IRQ` for the CoW slice, `BLK4_IRQ` for `/home`).
    irq: u8,
    enabled: bool,
}

impl VirtioBlkSlice {
    pub const fn new() -> Self {
        Self {
            regs: Regs::new(),
            slice_start_lba: 0,
            sectors: 0,
            irq: BLK3_IRQ,
            enabled: false,
        }
    }

    /// Bind the slice: `start_lba` is the first `persist0` sector, `sectors` the slice length.
    pub fn enable(&mut self, start_lba: u64, sectors: u64, irq: u8) {
        self.slice_start_lba = start_lba;
        self.sectors = sectors;
        self.irq = irq;
        self.enabled = true;
    }

    pub fn isr_pending(&self) -> bool {
        self.enabled && self.regs.isr_status != 0
    }

    pub fn handle_io(
        &mut self,
        off: u16,
        size: u8,
        is_in: bool,
        val: u32,
        ram: &GuestRam,
    ) -> (u32, Option<u8>) {
        if !self.enabled {
            return (if is_in { u32::MAX } else { 0 }, None);
        }
        if is_in {
            // Writable: offer no `VIRTIO_BLK_F_RO`.
            if (VIRTIO_REG_DEVICE_FEATURES..VIRTIO_REG_DEVICE_FEATURES + 4).contains(&off) {
                return (0, None);
            }
            let cfg = self.sectors.to_le_bytes();
            return (self.regs.read(off, size, &cfg), None);
        }
        match self.regs.write(off, val, ram) {
            Some(0) => (0, self.process_req(ram)),
            _ => (0, None),
        }
    }

    fn process_req(&mut self, ram: &GuestRam) -> Option<u8> {
        let sectors = self.sectors;
        let base = self.slice_start_lba;
        let vq = self.regs.queues[0].as_mut()?;
        let mut done = false;
        let mut tmp = [0u8; 4096];
        for _ in 0..=QUEUE_SIZE {
            let Some(chain) = next_chain(vq, ram) else {
                break;
            };
            let (status, written) = Self::serve_chain(base, sectors, ram, &chain.segs, &mut tmp);
            let ok = chain.segs.last().is_some_and(|&(addr, len, writable)| {
                writable && len >= 1 && ram.write(addr, &[status]).is_some()
            });
            let written = if ok { written.saturating_add(1) } else { 0 };
            if vq.push_used(ram, chain.head, written).is_some() {
                done = true;
            }
        }
        if done {
            self.regs.isr_status |= 1;
            Some(self.irq)
        } else {
            None
        }
    }

    fn serve_chain(
        base: u64,
        sectors: u64,
        ram: &GuestRam,
        segs: &[(u64, u32, bool)],
        tmp: &mut [u8; 4096],
    ) -> (u8, u32) {
        const S_OK: u8 = 0;
        const S_IOERR: u8 = 1;
        const S_UNSUPP: u8 = 2;
        if segs.len() < 2 {
            return (S_IOERR, 0);
        }
        let (_, status_len, status_w) = segs[segs.len() - 1];
        if !status_w || status_len < 1 {
            return (S_IOERR, 0);
        }
        let (hdr_addr, hdr_len, hdr_w) = segs[0];
        if hdr_w || hdr_len < 16 {
            return (S_IOERR, 0);
        }
        let mut hdr = [0u8; 16];
        if ram.read(hdr_addr, &mut hdr).is_none() {
            return (S_IOERR, 0);
        }
        let req_type = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let mut sector = u64::from_le_bytes([
            hdr[8], hdr[9], hdr[10], hdr[11], hdr[12], hdr[13], hdr[14], hdr[15],
        ]);
        match req_type {
            0 => {
                // VIRTIO_BLK_T_IN (read from the slice).
                let mut written = 0u32;
                for &(addr, len, writable) in &segs[1..segs.len() - 1] {
                    let len_usize = len as usize;
                    if !writable || len_usize % SECTOR_SIZE != 0 {
                        return (S_IOERR, written);
                    }
                    let mut off = 0usize;
                    while off < len_usize {
                        let chunk = (len_usize - off).min(tmp.len());
                        let n_sec = (chunk / SECTOR_SIZE) as u64;
                        if sector.checked_add(n_sec).is_none_or(|end| end > sectors) {
                            return (S_IOERR, written);
                        }
                        let Some(lba) = base.checked_add(sector) else {
                            return (S_IOERR, written);
                        };
                        let Some(dst_gpa) = addr.checked_add(off as u64) else {
                            return (S_IOERR, written);
                        };
                        let Some(next_written) = written.checked_add(chunk as u32) else {
                            return (S_IOERR, written);
                        };
                        if crate::host_blk::read(lba, &mut tmp[..chunk]).is_err() {
                            return (S_IOERR, written);
                        }
                        // Card 44.2: decrypt encrypted persist0 slices on read (locked -> I/O error).
                        if let Err(()) = crate::crypt::slice_prepare_read(lba, &mut tmp[..chunk]) {
                            return (S_IOERR, written);
                        }
                        if ram.write(dst_gpa, &tmp[..chunk]).is_none() {
                            return (S_IOERR, written);
                        }
                        sector += n_sec;
                        off += chunk;
                        written = next_written;
                    }
                }
                (S_OK, written)
            }
            1 => {
                // VIRTIO_BLK_T_OUT (write to the slice).
                let mut written = 0u32;
                for &(addr, len, writable) in &segs[1..segs.len() - 1] {
                    let len_usize = len as usize;
                    if writable || len_usize % SECTOR_SIZE != 0 {
                        return (S_IOERR, written);
                    }
                    let mut off = 0usize;
                    while off < len_usize {
                        let chunk = (len_usize - off).min(tmp.len());
                        let n_sec = (chunk / SECTOR_SIZE) as u64;
                        if sector.checked_add(n_sec).is_none_or(|end| end > sectors) {
                            return (S_IOERR, written);
                        }
                        let Some(lba) = base.checked_add(sector) else {
                            return (S_IOERR, written);
                        };
                        let Some(src_gpa) = addr.checked_add(off as u64) else {
                            return (S_IOERR, written);
                        };
                        let Some(next_written) = written.checked_add(chunk as u32) else {
                            return (S_IOERR, written);
                        };
                        if ram.read(src_gpa, &mut tmp[..chunk]).is_none() {
                            return (S_IOERR, written);
                        }
                        // Card 44.2: encrypt encrypted persist0 slices before writing.
                        if let Err(()) = crate::crypt::slice_prepare_write(lba, &mut tmp[..chunk]) {
                            return (S_IOERR, written);
                        }
                        if crate::host_blk::write(lba, &tmp[..chunk]).is_err() {
                            return (S_IOERR, written);
                        }
                        sector += n_sec;
                        off += chunk;
                        written = next_written;
                    }
                }
                (S_OK, written)
            }
            4 => {
                // VIRTIO_BLK_T_FLUSH.
                crate::host_blk::flush().map_or((S_IOERR, 0), |_| (S_OK, 0))
            }
            _ => (S_UNSUPP, 0), // e.g. T_GET_ID
        }
    }
}

/// RAII host-interrupt window (card 47.1): `open` executes `sti` when host IF is 0 and the drop
/// restores IF=0 with `cli`, so an early return can never leave interrupts enabled on the
/// VMEXIT path. A no-op when IF was already 1.
struct HostIrqWindow {
    opened: bool,
}

impl HostIrqWindow {
    fn open() -> Self {
        let rflags: u64;
        // SAFETY: `pushfq; pop` only reads RFLAGS into a register (balanced stack use).
        unsafe {
            core::arch::asm!("pushfq", "pop {}", out(reg) rflags, options(nomem, preserves_flags));
        }
        let opened = rflags & (1 << 9) == 0;
        if opened {
            // SAFETY: the host IDT is loaded on every CPU and GIF=1 between VMEXIT and VMRUN
            // (same as the EXIT_INTR `sti; nop; cli` window). The LAPIC timer/wakeup/spurious
            // handlers only bump `TICKS` and send EOI; they take no locks, so no lock held by
            // this CPU can be re-entered from IRQ context. `Drop` restores IF=0.
            unsafe { core::arch::asm!("sti", options(nomem, nostack)) };
        }
        Self { opened }
    }
}

impl Drop for HostIrqWindow {
    fn drop(&mut self) {
        if self.opened {
            // SAFETY: restores the IF=0 state that `open` observed on entry.
            unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
        }
    }
}

/// All devices of one domain.
pub struct VirtioDevices {
    pub console: VirtioConsole,
    pub blk: VirtioBlk,
    pub blk2: VirtioBlkRo,
    pub vsock: VirtioVsock,
    pub gpu: VirtioGpu,
    pub input: VirtioInput,
    pub input_ptr: VirtioInput,
    pub net: VirtioNet,
    pub snd: VirtioSnd,
    pub blk3: VirtioBlkSlice,
    pub blk4: VirtioBlkSlice,
}

impl VirtioDevices {
    pub const fn new(dom_id: u32) -> Self {
        Self {
            console: VirtioConsole::new(),
            blk: VirtioBlk::new(),
            blk2: VirtioBlkRo::new(),
            vsock: VirtioVsock::new(),
            gpu: VirtioGpu::new(),
            input: VirtioInput::new(),
            input_ptr: VirtioInput::new_pointer(),
            net: VirtioNet::new(dom_id),
            snd: VirtioSnd::new(),
            blk3: VirtioBlkSlice::new(),
            blk4: VirtioBlkSlice::new(),
        }
    }

    /// Device lock class guarding the legacy device behind `port` (card 47.1); mirrors the
    /// dispatch in [`Self::handle_io`].
    pub fn lock_class(port: u16) -> crate::domain::DevLock {
        use crate::domain::DevLock;
        if port >= BLK3_BASE {
            DevLock::Blk
        } else if port >= SND_BASE {
            DevLock::Snd
        } else if port >= BLK2_BASE {
            DevLock::Blk
        } else if port >= VSOCK_BASE {
            DevLock::Console
        } else if port >= BLK_BASE {
            DevLock::Blk
        } else {
            DevLock::Console
        }
    }

    /// Handle an `IN`/`OUT` of `size` bytes on `port` (`0xC000..=0xC13F`). Returns the IN
    /// result (zero-extended) and the virtual IRQ to assert, if a device completed work.
    pub fn handle_io(
        &mut self,
        dom_id: u32,
        vcpu_id: u8,
        port: u16,
        size: u8,
        is_in: bool,
        val: u32,
        ram: &GuestRam,
    ) -> (u32, Option<u8>) {
        if port >= BLK4_BASE {
            self.blk4.handle_io(port - BLK4_BASE, size, is_in, val, ram)
        } else if port >= BLK3_BASE {
            self.blk3.handle_io(port - BLK3_BASE, size, is_in, val, ram)
        } else if port >= SND_BASE {
            self.snd.handle_io(
                port - SND_BASE,
                size,
                is_in,
                val,
                ram,
                dom_id as u16,
                vcpu_id,
            )
        } else if port >= BLK2_BASE {
            self.blk2.handle_io(port - BLK2_BASE, size, is_in, val, ram)
        } else if port >= VSOCK_BASE {
            self.vsock
                .handle_io(port - VSOCK_BASE, size, is_in, val, ram)
        } else if port >= BLK_BASE {
            self.blk.handle_io(port - BLK_BASE, size, is_in, val, ram)
        } else {
            self.console
                .handle_io(dom_id, port - CONSOLE_BASE, size, is_in, val, ram)
        }
    }
}
