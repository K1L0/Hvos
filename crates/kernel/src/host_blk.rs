//! Host-facing legacy `virtio-blk` PCI driver (card 22.2): the persistence disk QEMU attaches with
//! `-drive file=...,if=none,id=persist0,format=raw -device virtio-blk-pci,drive=persist0,disable-modern=on`.
//!
//! The hypervisor talks to the real (host-side) PCI bus 0 with config mechanism #1, finds
//! `1af4:1001`, negotiates at most `VIRTIO_BLK_F_FLUSH`, sets up request queue 0 and polls it (no
//! interrupts). The queue, the request header/status page and one 4 KiB bounce buffer are
//! allocated once in [`init`] and kept for the life of the hypervisor, so using the disk never
//! changes the free-frame count. `dom0` reaches it through `Hc::HostBlkIo = 38`
//! (`hypercall.rs`). Register map: docs/STORAGE.md, docs/VIRTIO.md.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use hv_abi::Errno;

use crate::smp::IrqSpinLock;

const VIRTIO_VENDOR: u32 = 0x1AF4;
/// Legacy (transitional) `virtio-blk` PCI device ID.
const VIRTIO_BLK_DEVICE: u32 = 0x1001;
/// `VIRTIO_BLK_F_RO`: read-only device (identifies the secondary `gui-rootfs.ext4` drive, card 32.0).
const VIRTIO_BLK_F_RO: u32 = 1 << 5;
/// `VIRTIO_BLK_F_FLUSH`: the device supports `VIRTIO_BLK_T_FLUSH`.
const VIRTIO_BLK_F_FLUSH: u32 = 1 << 9;

// Legacy I/O register offsets from BAR0.
const REG_DEVICE_FEATURES: u16 = 0x00;
const REG_GUEST_FEATURES: u16 = 0x04;
const REG_QUEUE_PFN: u16 = 0x08;
const REG_QUEUE_SIZE: u16 = 0x0C;
const REG_QUEUE_SELECT: u16 = 0x0E;
const REG_QUEUE_NOTIFY: u16 = 0x10;
const REG_STATUS: u16 = 0x12;
const REG_ISR: u16 = 0x13;
/// Device config: 64-bit capacity in 512-byte sectors.
const REG_CONFIG_CAPACITY: u16 = 0x14;

const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FAILED: u8 = 0x80;

const T_IN: u32 = 0;
const T_OUT: u32 = 1;
const T_FLUSH: u32 = 4;

const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;
/// `avail.flags` bit 0: the driver does not want interrupts.
const AVAIL_F_NO_INTERRUPT: u16 = 1;

const SECTOR: usize = 512;
const PAGE: u64 = 4096;
/// Sectors one request moves (the bounce buffer is one page).
const MAX_SECTORS: usize = PAGE as usize / SECTOR;
/// Request header size (`type`, `reserved`, `sector`).
const HDR_LEN: usize = 16;
/// Offset of the one-byte status inside the header page.
const STATUS_OFF: usize = 16;
/// Spin budget for the device to complete a request before the call reports `Busy`.
const IO_SPIN: u32 = 50_000_000;

struct HostBlk {
    io: u16,
    flush: bool,
    /// Capacity in 512-byte sectors.
    sectors: u64,
    queue_size: u16,
    desc: *mut u8,
    avail: *mut u8,
    used: *mut u8,
    last_used: u16,
    avail_idx: u16,
    /// Header + status page and the bounce page (virtual and physical).
    hdr: *mut u8,
    hdr_pa: u64,
    data: *mut u8,
    data_pa: u64,
}

// SAFETY: the raw pointers address frames owned by this driver for the life of the hypervisor
// and are only dereferenced while holding the `DISK` mutex.
unsafe impl Send for HostBlk {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveBackend {
    None,
    Nvme,
    Ahci,
    Virtio,
}

static ACTIVE: IrqSpinLock<ActiveBackend> = IrqSpinLock::new(ActiveBackend::None);
static DISK: IrqSpinLock<Option<HostBlk>> = IrqSpinLock::new(None);
/// Secondary read-only host `virtio-blk` backing `gui-rootfs.ext4` (`/dev/vdb` in GUI/DISP guests,
/// card 32.0).
static GUI_DISK: IrqSpinLock<Option<HostBlk>> = IrqSpinLock::new(None);
/// Optional second read-only host `virtio-blk` backing `trixie-rootfs.ext4` when both XFCE and
/// Debian templates are attached in the same session (`HVOS_ATTACH_DEBIAN=1`).
static DEBIAN_DISK: IrqSpinLock<Option<HostBlk>> = IrqSpinLock::new(None);

/// Resolved read-only backing source for guest `/dev/vdb` (`VirtioBlkRo`, `DISK_ATTACH_GUI_RO`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuiRoBacking {
    /// Dedicated host PCI read-only `gui0` (`virtio-blk` #1).
    HostGuiPci { sectors: u64 },
    /// Dedicated host PCI read-only `deb0` (`virtio-blk` #2).
    HostDebianPci { sectors: u64 },
    /// Direct LBA window inside the host `HVOSCAT1` AHCI catalog (zero RAM copy, read-only).
    CatalogWindow { start_lba: u64, sectors: u64 },
}

impl GuiRoBacking {
    pub const fn sectors(self) -> u64 {
        match self {
            Self::HostGuiPci { sectors }
            | Self::HostDebianPci { sectors }
            | Self::CatalogWindow { sectors, .. } => sectors,
        }
    }
}

/// Resolve the read-only template disk backing for `DISK_ATTACH_GUI_RO` (`arg = 0` for `gui0`,
/// `arg = 1` for `deb0`). Prefers dedicated host PCI RO drives when attached and falls back to
/// the `HVOSCAT1` AHCI image catalog (`img-bind` override -> `xfce`/`gui` or `trixie`).
pub fn resolve_gui_ro(use_debian: bool, prefer_xfce: bool) -> Result<GuiRoBacking, Errno> {
    if use_debian {
        if let Some(sectors) = DEBIAN_DISK.lock().as_ref().map(|d| d.sectors) {
            return Ok(GuiRoBacking::HostDebianPci { sectors });
        }
        if let Ok((start_lba, sectors)) = crate::img_cat::resolve_template_slot(1, false) {
            return Ok(GuiRoBacking::CatalogWindow { start_lba, sectors });
        }
        // Preserve single-PCI-drive `HVOS_GUI_TEMPLATE=debian` sessions where `GUI_DISK` carries Debian.
        if let Some(sectors) = GUI_DISK.lock().as_ref().map(|d| d.sectors) {
            return Ok(GuiRoBacking::HostGuiPci { sectors });
        }
        Err(Errno::NoEnt)
    } else {
        if let Some(sectors) = GUI_DISK.lock().as_ref().map(|d| d.sectors) {
            return Ok(GuiRoBacking::HostGuiPci { sectors });
        }
        if let Ok((start_lba, sectors)) = crate::img_cat::resolve_template_slot(0, prefer_xfce) {
            return Ok(GuiRoBacking::CatalogWindow { start_lba, sectors });
        }
        Err(Errno::NoEnt)
    }
}

/// Whether the secondary read-only GUI rootfs disk (`gui-rootfs.ext4` or `HVOSCAT1` `gui0`) was detected.
#[allow(dead_code)]
pub fn gui_present() -> bool {
    gui_sectors().is_some()
}

/// Capacity in 512-byte sectors of the secondary read-only GUI rootfs disk (dedicated host PCI
/// `gui0` if attached, otherwise resolved `HVOSCAT1` `gui0` entry).
pub fn gui_sectors() -> Option<u64> {
    if let Some(sectors) = GUI_DISK.lock().as_ref().map(|d| d.sectors) {
        return Some(sectors);
    }
    crate::img_cat::resolve_template_slot(0, false)
        .ok()
        .map(|(_, s)| s)
}

/// Capacity in 512-byte sectors of the optional read-only Debian rootfs disk (dedicated host PCI
/// `deb0` if attached, otherwise resolved `HVOSCAT1` `deb0` entry).
pub fn debian_sectors() -> Option<u64> {
    if let Some(sectors) = DEBIAN_DISK.lock().as_ref().map(|d| d.sectors) {
        return Some(sectors);
    }
    crate::img_cat::resolve_template_slot(1, false)
        .ok()
        .map(|(_, s)| s)
}

fn ro_read(
    disk: &IrqSpinLock<Option<HostBlk>>,
    mut sector: u64,
    buf: &mut [u8],
) -> Result<(), Errno> {
    if buf.is_empty() || buf.len() % SECTOR != 0 {
        return Err(Errno::Inval);
    }
    let mut g = disk.lock();
    let d = g.as_mut().ok_or(Errno::NoEnt)?;
    for chunk in buf.chunks_mut(PAGE as usize) {
        d.check(sector, chunk.len())?;
        d.request(T_IN, sector, chunk.len())?;
        // SAFETY: `d.data` is a 4 KiB buffer owned by `disk`, `chunk.len() <= PAGE`, and
        // `request` completed successfully before returning.
        unsafe { core::ptr::copy_nonoverlapping(d.data, chunk.as_mut_ptr(), chunk.len()) };
        sector += (chunk.len() / SECTOR) as u64;
    }
    Ok(())
}

/// Read `buf.len() / 512` sectors from the secondary read-only GUI rootfs disk starting at
/// `sector`. Splits transfers larger than one page (`4096` bytes) into page-sized requests.
pub fn gui_read(sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
    ro_read(&GUI_DISK, sector, buf)
}

/// Read `buf.len() / 512` sectors from the optional read-only Debian rootfs disk starting at
/// `sector`.
pub fn debian_read(sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
    ro_read(&DEBIAN_DISK, sector, buf)
}

/// Whether a host block backend (NVMe, AHCI, or `virtio-blk`) was found and initialised.
pub fn present() -> bool {
    *ACTIVE.lock() != ActiveBackend::None
}

/// Whether bare-metal AHCI is currently selected as the primary host block backend.
pub fn ahci_is_active() -> bool {
    *ACTIVE.lock() == ActiveBackend::Ahci
}

/// Snapshot of the discovered AHCI SATA disk (if any) for `HOST_BLK_AHCI_INFO` / `hw-report`.
pub fn ahci_info() -> hv_abi::AhciInfo {
    crate::ahci::info(ahci_is_active())
}

/// The disk's capacity in 512-byte sectors.
pub fn sectors() -> Option<u64> {
    match *ACTIVE.lock() {
        ActiveBackend::Nvme => crate::nvme::sectors(),
        ActiveBackend::Ahci => crate::ahci::sectors(),
        ActiveBackend::Virtio => DISK.lock().as_ref().map(|d| d.sectors),
        ActiveBackend::None => None,
    }
}

/// Read `buf.len() / 512` sectors starting at `sector` (`buf.len()` a non-zero multiple of 512,
/// at most one page).
pub fn read(sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
    match *ACTIVE.lock() {
        ActiveBackend::Nvme => return crate::nvme::read(sector, buf),
        ActiveBackend::Ahci => return crate::ahci::read(sector, buf),
        ActiveBackend::None => return Err(Errno::NoSys),
        ActiveBackend::Virtio => {}
    }
    let mut g = DISK.lock();
    let d = g.as_mut().ok_or(Errno::NoSys)?;
    d.check(sector, buf.len())?;
    d.request(T_IN, sector, buf.len())?;
    // SAFETY: `data` is a one-page buffer owned by the driver, `buf.len() <= PAGE`, and the
    // device finished writing it (`request` returned Ok).
    unsafe { core::ptr::copy_nonoverlapping(d.data, buf.as_mut_ptr(), buf.len()) };
    Ok(())
}

/// Write `buf.len() / 512` sectors starting at `sector` (same size rules as [`read`]).
pub fn write(sector: u64, buf: &[u8]) -> Result<(), Errno> {
    match *ACTIVE.lock() {
        ActiveBackend::Nvme => return crate::nvme::write(sector, buf),
        ActiveBackend::Ahci => return crate::ahci::write(sector, buf),
        ActiveBackend::None => return Err(Errno::NoSys),
        ActiveBackend::Virtio => {}
    }
    let mut g = DISK.lock();
    let d = g.as_mut().ok_or(Errno::NoSys)?;
    d.check(sector, buf.len())?;
    // SAFETY: as in `read`; the device is idle (every request is awaited before returning).
    unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), d.data, buf.len()) };
    d.request(T_OUT, sector, buf.len())
}

/// Read an arbitrary multiple-of-512-byte buffer starting at `sector`, using AHCI's 128 KiB
/// multi-sector DMA bounce buffer when AHCI is active and chunking at 4 KiB on other backends.
pub fn read_sectors(mut sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
    if buf.is_empty() || buf.len() % SECTOR != 0 {
        return Err(Errno::Inval);
    }
    if *ACTIVE.lock() == ActiveBackend::Ahci {
        return crate::ahci::read_sectors(sector, buf);
    }
    for chunk in buf.chunks_mut(PAGE as usize) {
        read(sector, chunk)?;
        sector += (chunk.len() / SECTOR) as u64;
    }
    Ok(())
}

/// Write an arbitrary multiple-of-512-byte buffer starting at `sector`, using AHCI's 128 KiB
/// multi-sector DMA bounce buffer when AHCI is active and chunking at 4 KiB on other backends.
pub fn write_sectors(mut sector: u64, buf: &[u8]) -> Result<(), Errno> {
    if buf.is_empty() || buf.len() % SECTOR != 0 {
        return Err(Errno::Inval);
    }
    if *ACTIVE.lock() == ActiveBackend::Ahci {
        return crate::ahci::write_sectors(sector, buf);
    }
    for chunk in buf.chunks(PAGE as usize) {
        write(sector, chunk)?;
        sector += (chunk.len() / SECTOR) as u64;
    }
    Ok(())
}

/// Whether the active host block backend is currently locked read-only (`safe_ro == 1`).
pub fn is_safe_ro() -> bool {
    (safeguard_status() & hv_abi::HOST_BLK_FLAG_SAFE_RO) != 0
}

/// Flush the device's write cache (a no-op when `VIRTIO_BLK_F_FLUSH` was not offered).
pub fn flush() -> Result<(), Errno> {
    match *ACTIVE.lock() {
        ActiveBackend::Nvme => return crate::nvme::flush(),
        ActiveBackend::Ahci => return crate::ahci::flush(),
        ActiveBackend::None => return Err(Errno::NoSys),
        ActiveBackend::Virtio => {}
    }
    let mut g = DISK.lock();
    let d = g.as_mut().ok_or(Errno::NoSys)?;
    if !d.flush {
        return Ok(());
    }
    d.request(T_FLUSH, 0, 0)
}

/// Query safe-probe guard status flags for the active backend (`0` for `virtio-blk`).
pub fn safeguard_status() -> u64 {
    match *ACTIVE.lock() {
        ActiveBackend::Nvme => crate::nvme::safeguard_status().unwrap_or(0),
        ActiveBackend::Ahci => crate::ahci::safeguard_status().unwrap_or(0),
        ActiveBackend::Virtio | ActiveBackend::None => 0,
    }
}

/// Format LBA 0 of the attached NVMe namespace with the `HVOSNVME` signature header and unlock writes.
pub fn nvme_format_hvos() -> Result<(), Errno> {
    crate::nvme::format_hvos()
}

/// Toggle `safe_ro` on the attached NVMe namespace.
pub fn nvme_set_safe_ro(enable: bool, unsafe_override: bool) -> Result<(), Errno> {
    crate::nvme::set_safe_ro(enable, unsafe_override)
}

/// Format LBA 0 of the attached AHCI SATA disk with the `HVOSAHCI` persistent disk header,
/// verify readback, and unlock writes (`safe_ro = 0`).
pub fn ahci_format_hvos(expected_port: u8, expected_model_substr: &str) -> Result<(), Errno> {
    crate::ahci::format_hvos(expected_port, expected_model_substr)
}

/// Toggle `safe_ro` on the attached AHCI SATA disk.
pub fn ahci_set_safe_ro(enable: bool, unsafe_override: bool) -> Result<(), Errno> {
    crate::ahci::set_safe_ro(enable, unsafe_override)
}

impl HostBlk {
    fn check(&self, sector: u64, len: usize) -> Result<(), Errno> {
        let n = (len / SECTOR) as u64;
        if len == 0 || len % SECTOR != 0 || len / SECTOR > MAX_SECTORS {
            return Err(Errno::Inval);
        }
        match sector.checked_add(n) {
            Some(end) if end <= self.sectors => Ok(()),
            _ => Err(Errno::Inval),
        }
    }

    fn desc_set(&self, i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        // SAFETY: `desc` points at a table of `queue_size` 16-byte descriptors inside the frames
        // allocated for the queue, and `i < 3 <= queue_size` for every caller.
        unsafe {
            let d = self.desc.add(usize::from(i) * 16);
            write_volatile(d.cast::<u64>(), addr);
            write_volatile(d.add(8).cast::<u32>(), len);
            write_volatile(d.add(12).cast::<u16>(), flags);
            write_volatile(d.add(14).cast::<u16>(), next);
        }
    }

    /// Submit one request (`data_len` bytes of bounce buffer, 0 for a flush) and poll for it.
    fn request(&mut self, kind: u32, sector: u64, data_len: usize) -> Result<(), Errno> {
        // SAFETY: the header page is owned by the driver; the 16-byte header and the status byte
        // at `STATUS_OFF` lie inside it, and the device is idle.
        unsafe {
            write_volatile(self.hdr.cast::<u32>(), kind);
            write_volatile(self.hdr.add(4).cast::<u32>(), 0);
            write_volatile(self.hdr.add(8).cast::<u64>(), sector);
            write_volatile(self.hdr.add(STATUS_OFF), 0xFF);
        }
        self.desc_set(0, self.hdr_pa, HDR_LEN as u32, DESC_F_NEXT, 1);
        let status_idx = if data_len == 0 {
            1
        } else {
            let flags = if kind == T_IN {
                DESC_F_NEXT | DESC_F_WRITE
            } else {
                DESC_F_NEXT
            };
            self.desc_set(1, self.data_pa, data_len as u32, flags, 2);
            2
        };
        self.desc_set(
            status_idx,
            self.hdr_pa + STATUS_OFF as u64,
            1,
            DESC_F_WRITE,
            0,
        );
        // SAFETY: the avail ring is `4 + 2 * queue_size` bytes inside the queue frames; the slot
        // index is reduced modulo `queue_size`.
        unsafe {
            let slot = usize::from(self.avail_idx % self.queue_size);
            write_volatile(self.avail.add(4 + slot * 2).cast::<u16>(), 0);
            fence(Ordering::SeqCst);
            self.avail_idx = self.avail_idx.wrapping_add(1);
            write_volatile(self.avail.add(2).cast::<u16>(), self.avail_idx);
        }
        fence(Ordering::SeqCst);
        outw(self.io + REG_QUEUE_NOTIFY, 0);

        let mut left = IO_SPIN;
        loop {
            // SAFETY: the used ring header lies inside the queue frames.
            let idx = unsafe { read_volatile(self.used.add(2).cast::<u16>()) };
            if idx != self.last_used {
                break;
            }
            if left == 0 {
                // The device still owns the descriptors; resync so the next call starts clean.
                self.last_used = idx;
                return Err(Errno::Busy);
            }
            left -= 1;
            core::hint::spin_loop();
        }
        fence(Ordering::SeqCst);
        self.last_used = self.last_used.wrapping_add(1);
        // Reading ISR acknowledges any legacy INTx the device raised (interrupts are never used).
        let _ = inb(self.io + REG_ISR);
        // SAFETY: the status byte is inside the header page, written by the device.
        let status = unsafe { read_volatile(self.hdr.add(STATUS_OFF)) };
        if status == 0 {
            Ok(())
        } else {
            Err(Errno::Fault)
        }
    }
}

/// Find, initialise and stash the host disk(s). Prints `[host-blk]` lines.
/// Selects between bare-metal NVMe, bare-metal AHCI (SATA), and legacy host `virtio-blk`
/// according to `hvos_blk=...` and `hvos_no_nvme=1` (auto-preferring AHCI when `hvos_no_nvme=1`
/// is set), and always probes for read-only `gui-rootfs.ext4` / `trixie-rootfs.ext4` drives.
pub fn init(hhdm: u64) {
    use hv_abi::boot_policy::BlkBackendPref;
    let flags = crate::boot::boot_flags();
    let mut chosen = ActiveBackend::None;

    match flags.blk_pref {
        BlkBackendPref::Ahci => {
            if flags.no_nvme {
                arch_x86_64::serial_println!(
                    "[nvme] skipped (cmdline hvos_no_nvme=1): host NVMe probing disabled"
                );
                crate::fb::early_log_warn(format_args!(
                    "[nvme] skipped (cmdline hvos_no_nvme=1) safe_ro=1"
                ));
            } else {
                arch_x86_64::serial_println!(
                    "[nvme] skipped (cmdline hvos_blk=ahci): AHCI selected as host block backend"
                );
            }
            if crate::ahci::init(hhdm) {
                chosen = ActiveBackend::Ahci;
            }
        }
        BlkBackendPref::Nvme => {
            if crate::nvme::init(hhdm) {
                chosen = ActiveBackend::Nvme;
            }
            let _ = crate::ahci::init(hhdm);
        }
        BlkBackendPref::Virtio => {
            if flags.no_nvme {
                arch_x86_64::serial_println!(
                    "[nvme] skipped (cmdline hvos_no_nvme=1): host NVMe probing disabled"
                );
            }
            let _ = crate::ahci::init(hhdm);
        }
        BlkBackendPref::Auto => {
            if crate::nvme::init(hhdm) {
                chosen = ActiveBackend::Nvme;
                let _ = crate::ahci::init(hhdm);
            } else if crate::ahci::init(hhdm) {
                chosen = ActiveBackend::Ahci;
            }
        }
    }

    match chosen {
        ActiveBackend::Nvme => {
            if let Some(s) = crate::nvme::sectors() {
                arch_x86_64::serial_println!(
                    "[host-blk] using bare-metal NVMe backend (sectors={})",
                    s
                );
            }
        }
        ActiveBackend::Ahci => {
            if let Some(s) = crate::ahci::sectors() {
                arch_x86_64::serial_println!(
                    "[host-blk] using bare-metal AHCI backend (sectors={})",
                    s
                );
            }
        }
        ActiveBackend::None | ActiveBackend::Virtio => match probe(hhdm, false, 0) {
            Some(d) => {
                arch_x86_64::serial_println!(
                    "[host-blk] virtio-blk io=0x{:x} sectors={} flush={} queue={}",
                    d.io,
                    d.sectors,
                    d.flush,
                    d.queue_size
                );
                *DISK.lock() = Some(d);
                chosen = ActiveBackend::Virtio;
            }
            None => arch_x86_64::serial_println!("[host-blk] no host virtio-blk"),
        },
    }
    *ACTIVE.lock() = chosen;
    if let Some(g) = probe(hhdm, true, 0) {
        arch_x86_64::serial_println!(
            "[host-blk] gui-rootfs ro io=0x{:x} sectors={} queue={}",
            g.io,
            g.sectors,
            g.queue_size
        );
        *GUI_DISK.lock() = Some(g);
    }
    if let Some(d) = probe(hhdm, true, 1) {
        arch_x86_64::serial_println!(
            "[host-blk] debian-rootfs ro io=0x{:x} sectors={} queue={}",
            d.io,
            d.sectors,
            d.queue_size
        );
        *DEBIAN_DISK.lock() = Some(d);
    }
}

fn probe(hhdm: u64, want_ro: bool, mut skip: usize) -> Option<HostBlk> {
    let dev = (0u32..32).find(|&d| {
        let id = pci_read(d, 0);
        if id & 0xFFFF != VIRTIO_VENDOR || id >> 16 != VIRTIO_BLK_DEVICE {
            return false;
        }
        let bar0 = pci_read(d, 0x10);
        if bar0 & 1 == 0 || bar0 & 0xFFFC == 0 {
            return false;
        }
        let cmd = pci_read(d, 0x04);
        pci_write(d, 0x04, (cmd & 0xFFFF) | 0x5);
        let io = (bar0 & 0xFFFC) as u16;
        let is_ro = (inl(io + REG_DEVICE_FEATURES) & VIRTIO_BLK_F_RO) != 0;
        if is_ro != want_ro {
            return false;
        }
        if skip > 0 {
            skip -= 1;
            return false;
        }
        true
    })?;
    // Enable I/O space + bus mastering.
    let cmd = pci_read(dev, 0x04);
    pci_write(dev, 0x04, (cmd & 0xFFFF) | 0x5);
    let bar0 = pci_read(dev, 0x10);
    if bar0 & 1 == 0 || bar0 & 0xFFFC == 0 {
        return None;
    }
    let io = (bar0 & 0xFFFC) as u16;

    outb(io + REG_STATUS, 0);
    outb(io + REG_STATUS, STATUS_ACKNOWLEDGE);
    outb(io + REG_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER);
    let features = inl(io + REG_DEVICE_FEATURES);
    let flush = !want_ro && (features & VIRTIO_BLK_F_FLUSH != 0);
    let guest_feat =
        (if flush { VIRTIO_BLK_F_FLUSH } else { 0 }) | (if want_ro { VIRTIO_BLK_F_RO } else { 0 });
    outl(io + REG_GUEST_FEATURES, guest_feat);
    let lo = u64::from(inl(io + REG_CONFIG_CAPACITY));
    let hi = u64::from(inl(io + REG_CONFIG_CAPACITY + 4));
    let sectors = lo | (hi << 32);

    outw(io + REG_QUEUE_SELECT, 0);
    let size = inw(io + REG_QUEUE_SIZE);
    if size < 4 || !size.is_power_of_two() || sectors == 0 {
        outb(io + REG_STATUS, STATUS_FAILED);
        return None;
    }
    let n = u64::from(size);
    let avail_end = 16 * n + 6 + 2 * n;
    let used_off = avail_end.div_ceil(PAGE) * PAGE;
    let total = used_off + 6 + 8 * n;
    let pa = alloc_dma(total.div_ceil(PAGE))?;
    let hdr_pa = alloc_dma(1)?;
    let data_pa = alloc_dma(1)?;
    let base = (hhdm + pa) as *mut u8;
    // SAFETY: `base..base + frames * PAGE` was just allocated and zeroed; every offset below is
    // inside it by construction of `used_off` / `total`.
    let (avail, used) = unsafe { (base.add((16 * n) as usize), base.add(used_off as usize)) };
    // SAFETY: the avail ring header lies inside the queue frames.
    unsafe { write_volatile(avail.cast::<u16>(), AVAIL_F_NO_INTERRUPT) };
    outl(io + REG_QUEUE_PFN, (pa / PAGE) as u32);
    outb(
        io + REG_STATUS,
        STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_DRIVER_OK,
    );
    Some(HostBlk {
        io,
        flush,
        sectors,
        queue_size: size,
        desc: base,
        avail,
        used,
        last_used: 0,
        avail_idx: 0,
        hdr: (hhdm + hdr_pa) as *mut u8,
        hdr_pa,
        data: (hhdm + data_pa) as *mut u8,
        data_pa,
    })
}

/// Contiguous zeroed frames; the physical address doubles as the bus address (no IOMMU).
fn alloc_dma(frames: u64) -> Option<u64> {
    use arch_x86_64::svm::FrameSource;
    crate::hv::KernelFrames.alloc_zeroed_contiguous(frames, 1)
}

fn pci_addr(dev: u32, reg: u32) -> u32 {
    0x8000_0000 | (dev << 11) | (reg & 0xFC)
}

fn pci_read(dev: u32, reg: u32) -> u32 {
    outl(0xCF8, pci_addr(dev, reg));
    inl(0xCFC)
}

fn pci_write(dev: u32, reg: u32, val: u32) {
    outl(0xCF8, pci_addr(dev, reg));
    outl(0xCFC, val);
}

fn outb(port: u16, v: u8) {
    // SAFETY: port I/O to the PCI configuration ports or to the BAR0 range of the virtio-blk
    // device this driver owns; `out` touches no memory.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags))
    }
}

fn outw(port: u16, v: u16) {
    // SAFETY: as for `outb`.
    unsafe {
        asm!("out dx, ax", in("dx") port, in("ax") v, options(nomem, nostack, preserves_flags))
    }
}

fn outl(port: u16, v: u32) {
    // SAFETY: as for `outb`.
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") v, options(nomem, nostack, preserves_flags))
    }
}

fn inb(port: u16) -> u8 {
    let v: u8;
    // SAFETY: as for `outb`; `in` only writes the output register.
    unsafe {
        asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack, preserves_flags))
    }
    v
}

fn inw(port: u16) -> u16 {
    let v: u16;
    // SAFETY: as for `inb`.
    unsafe {
        asm!("in ax, dx", in("dx") port, out("ax") v, options(nomem, nostack, preserves_flags))
    }
    v
}

fn inl(port: u16) -> u32 {
    let v: u32;
    // SAFETY: as for `inb`.
    unsafe {
        asm!("in eax, dx", in("dx") port, out("eax") v, options(nomem, nostack, preserves_flags))
    }
    v
}
