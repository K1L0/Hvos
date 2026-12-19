//! Minimal bare-metal polling-mode AHCI 1.3.1 (SATA) storage controller driver.
//!
//! Enumerates AHCI controllers (`class=0x01, subclass=0x06, prog_if=0x01`) via PCIe ECAM
//! (falling back to `0x0CF8`/`0x0CFC`), maps ABAR (BAR5) uncached, performs `BOHC` BIOS/OS
//! handoff when supported, scans `PI` for active SATA disks (`PxSIG == 0x0000_0101`), allocates
//! DMA-safe Command List / Received FIS / Command Table / 4 KiB bounce buffers once at boot,
//! and exposes synchronous `IDENTIFY DEVICE`, 48-bit `READ DMA EXT`, 48-bit `WRITE DMA EXT`,
//! and `FLUSH CACHE EXT` behind `host_blk` (`Hc::HostBlkIo`).
//!
//! Safety: all writes are gated behind the same safe-probe / signature guard as NVMe
//! (`safe_ro=1` until formatted with `ahci-format-hvos --confirm`), and `hvos_no_nvme=1` is
//! honored independently so host NVMe stays completely untouched.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use hv_abi::Errno;
use virtio_modern::ahci::{
    ATA_CMD_FLUSH_CACHE_EXT, ATA_CMD_IDENTIFY, ATA_CMD_READ_DMA_EXT, ATA_CMD_WRITE_DMA_EXT,
    HVOS_AHCI_MAGIC, IdentifyInfo, SATA_SIG_ATA, ahci_target_matches, build_fis_h2d_reg,
    build_hvos_disk_header, parse_identify_device, verify_hvos_disk_header,
};

use crate::smp::IrqSpinLock;

// Generic Host Control MMIO register offsets from ABAR (BAR5).
const REG_CAP: usize = 0x00;
const REG_GHC: usize = 0x04;
const REG_IS: usize = 0x08;
const REG_PI: usize = 0x0C;
const REG_VS: usize = 0x10;
const REG_CAP2: usize = 0x24;
const REG_BOHC: usize = 0x28;

const CAP_S64A: u32 = 1 << 31;
const GHC_AE: u32 = 1 << 31;
const GHC_IE: u32 = 1 << 1;

const CAP2_BOH: u32 = 1 << 0;
const BOHC_BOS: u32 = 1 << 0;
const BOHC_OOS: u32 = 1 << 1;
const BOHC_BB: u32 = 1 << 4;

// Port MMIO register offsets from `ABAR + 0x100 + port * 0x80`.
const PORT_BASE: usize = 0x100;
const PORT_STRIDE: usize = 0x80;
const PX_CLB: usize = 0x00;
const PX_CLBU: usize = 0x04;
const PX_FB: usize = 0x08;
const PX_FBU: usize = 0x0C;
const PX_IS: usize = 0x10;
const PX_IE: usize = 0x14;
const PX_CMD: usize = 0x18;
const PX_TFD: usize = 0x20;
const PX_SIG: usize = 0x24;
const PX_SSTS: usize = 0x28;
const PX_SERR: usize = 0x30;
const PX_CI: usize = 0x38;

const PX_CMD_ST: u32 = 1 << 0;
const PX_CMD_FRE: u32 = 1 << 4;
const PX_CMD_FR: u32 = 1 << 14;
const PX_CMD_CR: u32 = 1 << 15;
const PX_CMD_ICC_MASK: u32 = 0xF << 28;
const PX_CMD_ICC_ACTIVE: u32 = 0x1 << 28;

const PX_IS_TFES: u32 = 1 << 30;

const TFD_ERR: u32 = 1 << 0;
const TFD_DRQ: u32 = 1 << 3;
const TFD_DF: u32 = 1 << 5;
const TFD_BSY: u32 = 1 << 7;

const SECTOR: usize = 512;
const PAGE: usize = 4096;
const MAX_SECTORS: usize = PAGE / SECTOR;
/// Optional 128 KiB (32-page, 256-sector) contiguous DMA bounce buffer for chunked catalog I/O.
const BULK_PAGES: u64 = 32;
pub const BULK_BYTES: usize = BULK_PAGES as usize * PAGE;

/// AHCI Command Header (32 bytes, slot 0 in `PxCLB`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AhciCmdHeader {
    /// Bits 4:0 = CFL (dwords), bit 6 = W (host->device write), bits 31:16 = PRDTL.
    dw0: u32,
    /// Physical Region Descriptor Byte Count transferred.
    prdbc: u32,
    /// Command Table Descriptor Base Address (128-byte aligned).
    ctba: u32,
    ctbau: u32,
    rsvd: [u32; 4],
}

/// AHCI Physical Region Descriptor Table entry (16 bytes, at offset `0x80` in Command Table).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AhciPrdtEntry {
    dba: u32,
    dbau: u32,
    rsvd: u32,
    /// Bits 21:0 = byte count minus 1 (must be odd -> even byte count), bit 31 = I (interrupt).
    dbc: u32,
}

struct AhciPort {
    bus: u8,
    dev: u8,
    func: u8,
    vendor: u16,
    device: u16,
    version: u32,
    ports_impl: u32,
    abar_pa: u64,
    port_va: usize,
    port: u8,
    s64a: bool,
    identify: IdentifyInfo,
    safe_ro: bool,
    hard_locked_ro: bool,
    has_hvos_magic: bool,
    allow_persist_slots: bool,
    clb_pa: u64,
    clb_va: *mut AhciCmdHeader,
    fb_pa: u64,
    ctba_pa: u64,
    ctba_va: *mut u8,
    data_pa: u64,
    data_va: *mut u8,
    /// Optional 128 KiB contiguous DMA bounce buffer (`0` / null when unavailable; falls back to
    /// the 4 KiB `data_pa` buffer cleanly without affecting single-sector / control ops).
    bulk_pa: u64,
    bulk_va: *mut u8,
}

// SAFETY: `AhciPort` owns its 4 control/data DMA pages plus optional 32-page bulk bounce buffer
// for the lifetime of the hypervisor and is only accessed while holding the `AHCI` `IrqSpinLock`.
unsafe impl Send for AhciPort {}

static AHCI: IrqSpinLock<Option<AhciPort>> = IrqSpinLock::new(None);

/// Whether an active AHCI SATA disk was identified and initialized.
#[allow(dead_code)]
pub fn present() -> bool {
    AHCI.lock().is_some()
}

/// Active SATA disk capacity in 512-byte sectors.
pub fn sectors() -> Option<u64> {
    AHCI.lock().as_ref().map(|p| p.identify.sectors)
}

/// Whether the bound AHCI disk currently enforces `safe_ro` (writes blocked with `-EPERM`).
pub fn is_safe_ro() -> Result<bool, Errno> {
    let g = AHCI.lock();
    let p = g.as_ref().ok_or(Errno::NoSys)?;
    Ok(p.safe_ro)
}

/// Active multi-sector DMA chunk size in bytes (`131072` when the 32-page bounce buffer is live,
/// otherwise `4096`).
#[allow(dead_code)]
pub fn bulk_dma_bytes() -> usize {
    AHCI.lock()
        .as_ref()
        .map(|p| if p.bulk_pa != 0 { BULK_BYTES } else { PAGE })
        .unwrap_or(0)
}

/// True when a formatted AHCI disk was detected and bare-metal safe mode allows persistent slots.
pub fn persist_slots_allowed() -> bool {
    AHCI.lock()
        .as_ref()
        .map(|p| p.allow_persist_slots && !p.safe_ro)
        .unwrap_or(false)
}

/// Query safe-probe guard status bitflags for the AHCI SATA disk, or `None` if absent.
pub fn safeguard_status() -> Option<u64> {
    let g = AHCI.lock();
    let p = g.as_ref()?;
    Some(p.flags_word())
}

/// Return a 128-byte [`hv_abi::AhciInfo`] snapshot (`present = 0` when no AHCI SATA disk exists).
pub fn info(active_backend: bool) -> hv_abi::AhciInfo {
    let g = AHCI.lock();
    let Some(p) = g.as_ref() else {
        return hv_abi::AhciInfo::default();
    };
    hv_abi::AhciInfo {
        present: 1,
        bus: p.bus,
        dev: p.dev,
        func: p.func,
        port: p.port,
        model_len: p.identify.model_len,
        serial_len: p.identify.serial_len,
        active_backend: u8::from(active_backend),
        vendor: p.vendor,
        device: p.device,
        version: p.version,
        abar_phys: p.abar_pa,
        sectors: p.identify.sectors,
        safeguard_flags: p.flags_word(),
        model: p.identify.model,
        serial: p.identify.serial,
        ports_impl: p.ports_impl,
        _reserved: [0; 24],
    }
}

/// Read `buf.len() / 512` sectors starting at 48-bit `sector` (`buf.len()` a non-zero multiple of
/// 512, at most 4096 bytes).
pub fn read(sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
    let mut g = AHCI.lock();
    let p = g.as_mut().ok_or(Errno::NoSys)?;
    p.check(sector, buf.len())?;
    let count = (buf.len() / SECTOR) as u16;
    p.submit_cmd(
        ATA_CMD_READ_DMA_EXT,
        sector,
        count,
        0x40,
        p.data_pa,
        buf.len(),
        false,
    )?;
    // SAFETY: `p.data_va` is a 4 KiB DMA page owned by `AhciPort`, `buf.len() <= PAGE`, and
    // `submit_cmd` completed the DMA transfer before returning `Ok`.
    unsafe { core::ptr::copy_nonoverlapping(p.data_va, buf.as_mut_ptr(), buf.len()) };
    Ok(())
}

/// Read an arbitrary multiple-of-512-byte buffer starting at `sector`, chunking in 128 KiB
/// (`BULK_BYTES`) DMA transfers when the contiguous bounce buffer is available (falling back to
/// 4 KiB chunks otherwise).
pub fn read_sectors(mut sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
    if buf.is_empty() || buf.len() % SECTOR != 0 {
        return Err(Errno::Inval);
    }
    let mut g = AHCI.lock();
    let p = g.as_mut().ok_or(Errno::NoSys)?;
    p.check_range(sector, buf.len())?;
    let (dma_pa, dma_va, chunk_max) = p.bulk_or_page();
    for chunk in buf.chunks_mut(chunk_max) {
        let count = (chunk.len() / SECTOR) as u16;
        p.submit_cmd(
            ATA_CMD_READ_DMA_EXT,
            sector,
            count,
            0x40,
            dma_pa,
            chunk.len(),
            false,
        )?;
        // SAFETY: `dma_va` owns `chunk_max` bytes, `chunk.len() <= chunk_max`, and the DMA read
        // completed synchronously before returning `Ok`.
        unsafe { core::ptr::copy_nonoverlapping(dma_va, chunk.as_mut_ptr(), chunk.len()) };
        sector += u64::from(count);
    }
    Ok(())
}

/// Write an arbitrary multiple-of-512-byte buffer starting at `sector` (gated behind `safe_ro`
/// and LBA 0 `HVOSAHCI` protection), chunking in 128 KiB DMA transfers when available.
pub fn write_sectors(mut sector: u64, buf: &[u8]) -> Result<(), Errno> {
    if buf.is_empty() || buf.len() % SECTOR != 0 {
        return Err(Errno::Inval);
    }
    let mut g = AHCI.lock();
    let p = g.as_mut().ok_or(Errno::NoSys)?;
    p.check_range(sector, buf.len())?;
    if p.safe_ro {
        arch_x86_64::serial_println!(
            "[ahci] blocked write (safe_ro=1) port={} lba={} count={} (HVOS_AHCI_SAFEGUARD_BLOCKED; run ahci-format-hvos --confirm)",
            p.port,
            sector,
            buf.len() / SECTOR
        );
        crate::fb::early_log_warn(format_args!(
            "[ahci] blocked write (safe_ro=1) port={} lba={} count={}",
            p.port,
            sector,
            buf.len() / SECTOR
        ));
        return Err(Errno::Perm);
    }
    if sector == 0 && p.has_hvos_magic {
        let mut lba0 = [0u8; SECTOR];
        lba0.copy_from_slice(&buf[..SECTOR]);
        if !verify_hvos_disk_header(&lba0) {
            arch_x86_64::serial_println!(
                "[ahci] blocked write to LBA 0 on port={} (protects HVOSAHCI header)",
                p.port
            );
            return Err(Errno::Perm);
        }
    }
    let (dma_pa, dma_va, chunk_max) = p.bulk_or_page();
    for chunk in buf.chunks(chunk_max) {
        let count = (chunk.len() / SECTOR) as u16;
        // SAFETY: `dma_va` owns `chunk_max` bytes, `chunk.len() <= chunk_max`, and the port is
        // idle between synchronous polling commands.
        unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), dma_va, chunk.len()) };
        p.submit_cmd(
            ATA_CMD_WRITE_DMA_EXT,
            sector,
            count,
            0x40,
            dma_pa,
            chunk.len(),
            true,
        )?;
        sector += u64::from(count);
    }
    Ok(())
}

/// Write `buf.len() / 512` sectors starting at 48-bit `sector` (gated behind `safe_ro`).
pub fn write(sector: u64, buf: &[u8]) -> Result<(), Errno> {
    let mut g = AHCI.lock();
    let p = g.as_mut().ok_or(Errno::NoSys)?;
    p.check(sector, buf.len())?;
    if p.safe_ro {
        arch_x86_64::serial_println!(
            "[ahci] blocked write (safe_ro=1) port={} lba={} count={} (HVOS_AHCI_SAFEGUARD_BLOCKED; run ahci-format-hvos --confirm)",
            p.port,
            sector,
            buf.len() / SECTOR
        );
        crate::fb::early_log_warn(format_args!(
            "[ahci] blocked write (safe_ro=1) port={} lba={} count={}",
            p.port,
            sector,
            buf.len() / SECTOR
        ));
        return Err(Errno::Perm);
    }
    if sector == 0 && p.has_hvos_magic {
        let mut lba0 = [0u8; SECTOR];
        lba0.copy_from_slice(&buf[..SECTOR]);
        if !verify_hvos_disk_header(&lba0) {
            arch_x86_64::serial_println!(
                "[ahci] blocked write to LBA 0 on port={} (protects HVOSAHCI header)",
                p.port
            );
            return Err(Errno::Perm);
        }
    }
    p.write_raw(sector, buf)
}

/// Flush the SATA drive volatile write cache via `FLUSH CACHE EXT` (`0xEA`).
pub fn flush() -> Result<(), Errno> {
    let mut g = AHCI.lock();
    let p = g.as_mut().ok_or(Errno::NoSys)?;
    p.submit_cmd(ATA_CMD_FLUSH_CACHE_EXT, 0, 0, 0, 0, 0, false)
}

/// Write the 512-byte `HVOSAHCI` persistent disk signature header to LBA 0, flush, verify
/// readback byte-for-byte, and unlock writes (`safe_ro = 0`).
///
/// Refuses with `-EPERM` if `hard_locked_ro` is set (`hvos_safe_ro=1` on an unformatted disk) or
/// if `expected_port` / `expected_model_substr` does not match the active AHCI disk.
pub fn format_hvos(expected_port: u8, expected_model_substr: &str) -> Result<(), Errno> {
    let mut g = AHCI.lock();
    let p = g.as_mut().ok_or(Errno::NoSys)?;
    if p.hard_locked_ro {
        arch_x86_64::serial_println!(
            "[ahci] blocked write (safe_ro=1) format refused (cmdline hvos_safe_ro=1)"
        );
        return Err(Errno::Perm);
    }
    if !ahci_target_matches(
        p.port,
        p.identify.model_str(),
        expected_port,
        expected_model_substr,
    ) {
        arch_x86_64::serial_println!(
            "[ahci] format refused: target mismatch (actual port={} model=\"{}\", expected port={} model=\"{}\")",
            p.port,
            p.identify.model_str(),
            expected_port,
            expected_model_substr
        );
        return Err(Errno::Perm);
    }

    let hdr = build_hvos_disk_header(&HVOS_AHCI_MAGIC, p.identify.sectors);
    let prev_ro = p.safe_ro;
    p.safe_ro = false;
    if let Err(e) = p.write_raw(0, &hdr) {
        p.safe_ro = prev_ro;
        return Err(e);
    }
    if let Err(e) = p.submit_cmd(ATA_CMD_FLUSH_CACHE_EXT, 0, 0, 0, 0, 0, false) {
        p.safe_ro = prev_ro;
        return Err(e);
    }

    // Verify readback of LBA 0 byte-for-byte before unlocking writes.
    let mut readback = [0u8; SECTOR];
    if let Err(e) = p.read_lba0_raw(&mut readback) {
        p.safe_ro = prev_ro;
        return Err(e);
    }
    if readback != hdr || !verify_hvos_disk_header(&readback) {
        p.safe_ro = prev_ro;
        arch_x86_64::serial_println!(
            "[ahci] format readback verification failed on port={}",
            p.port
        );
        return Err(Errno::Fault);
    }

    p.has_hvos_magic = true;
    p.safe_ro = false;
    p.allow_persist_slots = true;
    arch_x86_64::serial_println!(
        "[ahci] formatted port={} model=\"{}\" LBA 0 with HVOSAHCI header (sectors={}, safe_ro=0)",
        p.port,
        p.identify.model_str(),
        p.identify.sectors
    );
    Ok(())
}

/// Toggle `safe_ro` on the attached AHCI SATA disk.
pub fn set_safe_ro(enable: bool, unsafe_override: bool) -> Result<(), Errno> {
    let mut g = AHCI.lock();
    let p = g.as_mut().ok_or(Errno::NoSys)?;
    if enable {
        p.safe_ro = true;
        return Ok(());
    }
    if p.hard_locked_ro {
        arch_x86_64::serial_println!(
            "[ahci] blocked write (safe_ro=1) unlock refused (cmdline hvos_safe_ro=1)"
        );
        return Err(Errno::Perm);
    }
    if p.has_hvos_magic || unsafe_override {
        p.safe_ro = false;
        p.allow_persist_slots = true;
        return Ok(());
    }
    Err(Errno::Perm)
}

impl AhciPort {
    fn flags_word(&self) -> u64 {
        let mut flags = hv_abi::HOST_BLK_FLAG_IS_AHCI;
        if self.safe_ro {
            flags |= hv_abi::HOST_BLK_FLAG_SAFE_RO;
        }
        if self.has_hvos_magic {
            flags |= hv_abi::HOST_BLK_FLAG_HAS_MAGIC;
        }
        if self.hard_locked_ro {
            flags |= hv_abi::HOST_BLK_FLAG_HARD_LOCKED_RO;
        }
        flags
    }

    fn check(&self, sector: u64, len: usize) -> Result<(), Errno> {
        let n = (len / SECTOR) as u64;
        if len == 0 || len % SECTOR != 0 || len / SECTOR > MAX_SECTORS {
            return Err(Errno::Inval);
        }
        match sector.checked_add(n) {
            Some(end) if end <= self.identify.sectors => Ok(()),
            _ => Err(Errno::Inval),
        }
    }

    fn check_range(&self, sector: u64, len: usize) -> Result<(), Errno> {
        let n = (len / SECTOR) as u64;
        if len == 0 || len % SECTOR != 0 {
            return Err(Errno::Inval);
        }
        match sector.checked_add(n) {
            Some(end) if end <= self.identify.sectors => Ok(()),
            _ => Err(Errno::Inval),
        }
    }

    fn bulk_or_page(&self) -> (u64, *mut u8, usize) {
        if self.bulk_pa != 0 {
            (self.bulk_pa, self.bulk_va, BULK_BYTES)
        } else {
            (self.data_pa, self.data_va, PAGE)
        }
    }

    fn prd32(&self, off: usize) -> u32 {
        // SAFETY: `port_va + off` lies inside the uncached ABAR port register block.
        unsafe { read_volatile((self.port_va + off) as *const u32) }
    }

    fn pwr32(&self, off: usize, v: u32) {
        // SAFETY: `port_va + off` lies inside the uncached ABAR port register block.
        unsafe { write_volatile((self.port_va + off) as *mut u32, v) }
    }

    fn write_raw(&mut self, sector: u64, buf: &[u8]) -> Result<(), Errno> {
        let count = (buf.len() / SECTOR) as u16;
        // SAFETY: `data_va` is a 4 KiB DMA page owned by `AhciPort` and idle between requests.
        unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), self.data_va, buf.len()) };
        self.submit_cmd(
            ATA_CMD_WRITE_DMA_EXT,
            sector,
            count,
            0x40,
            self.data_pa,
            buf.len(),
            true,
        )
    }

    fn read_lba0_raw(&mut self, out: &mut [u8; SECTOR]) -> Result<(), Errno> {
        self.submit_cmd(
            ATA_CMD_READ_DMA_EXT,
            0,
            1,
            0x40,
            self.data_pa,
            SECTOR,
            false,
        )?;
        // SAFETY: `data_va` is a 4 KiB DMA page owned by `AhciPort` and transfer completed.
        unsafe { core::ptr::copy_nonoverlapping(self.data_va, out.as_mut_ptr(), SECTOR) };
        Ok(())
    }

    /// Submit one synchronous polling ATA command on command slot 0.
    #[allow(clippy::too_many_arguments)]
    fn submit_cmd(
        &mut self,
        cmd: u8,
        lba: u64,
        sector_count: u16,
        device: u8,
        dma_pa: u64,
        byte_count: usize,
        is_write: bool,
    ) -> Result<(), Errno> {
        if cmd == ATA_CMD_WRITE_DMA_EXT && self.safe_ro {
            arch_x86_64::serial_println!("[ahci] blocked write (safe_ro=1)");
            return Err(Errno::Perm);
        }
        if byte_count > BULK_BYTES || (byte_count != 0 && byte_count % 2 != 0) {
            return Err(Errno::Inval);
        }
        if byte_count > 0 && dma_pa == 0 {
            return Err(Errno::Inval);
        }

        // Wait until port is no longer busy (BSY | DRQ == 0), up to 5 seconds.
        let ready_deadline = tsc_deadline_ms(5_000);
        while (self.prd32(PX_TFD) & (TFD_BSY | TFD_DRQ)) != 0 {
            if tsc_expired(ready_deadline) {
                return Err(Errno::Busy);
            }
            core::hint::spin_loop();
        }

        // Clear stale port interrupt and SATA error status bits (RWC).
        self.pwr32(PX_IS, 0xFFFF_FFFF);
        self.pwr32(PX_SERR, 0xFFFF_FFFF);

        // Zero Command Table (first 256 bytes cover CFIS, ACMD, reserved, and PRDT[0]).
        // SAFETY: `ctba_va` points to a dedicated 4 KiB page owned by `AhciPort`.
        unsafe { core::ptr::write_bytes(self.ctba_va, 0, 256) };

        // Populate 20-byte Register H2D FIS at offset 0x00 of Command Table.
        let fis = build_fis_h2d_reg(cmd, lba, sector_count, device);
        // SAFETY: `ctba_va` is a valid 4 KiB page; `fis` is 20 bytes.
        unsafe { core::ptr::copy_nonoverlapping(fis.as_ptr(), self.ctba_va, fis.len()) };

        let prdtl: u32 = if byte_count > 0 {
            let prdt = AhciPrdtEntry {
                dba: dma_pa as u32,
                dbau: if self.s64a { (dma_pa >> 32) as u32 } else { 0 },
                rsvd: 0,
                dbc: (byte_count - 1) as u32,
            };
            // SAFETY: PRDT entry 0 lives at offset `0x80` inside the 4 KiB Command Table page.
            unsafe { write_volatile(self.ctba_va.add(0x80).cast::<AhciPrdtEntry>(), prdt) };
            1
        } else {
            0
        };

        // Program Command Header slot 0 (CFL = 5 dwords = 20-byte Reg H2D FIS).
        let hdr = AhciCmdHeader {
            dw0: 5 | (if is_write { 1 << 6 } else { 0 }) | (prdtl << 16),
            prdbc: 0,
            ctba: self.ctba_pa as u32,
            ctbau: if self.s64a {
                (self.ctba_pa >> 32) as u32
            } else {
                0
            },
            rsvd: [0; 4],
        };
        // SAFETY: `clb_va` points to a dedicated 4 KiB Command List page owned by `AhciPort`.
        unsafe { write_volatile(self.clb_va, hdr) };
        fence(Ordering::SeqCst);

        // Issue command slot 0 and poll until cleared (up to 10 seconds for HDD flush/spin-up).
        self.pwr32(PX_CI, 1 << 0);
        let io_deadline = tsc_deadline_ms(10_000);
        loop {
            let is = self.prd32(PX_IS);
            if (is & PX_IS_TFES) != 0 {
                let tfd = self.prd32(PX_TFD);
                self.pwr32(PX_IS, 0xFFFF_FFFF);
                self.pwr32(PX_SERR, 0xFFFF_FFFF);
                arch_x86_64::serial_println!(
                    "[ahci] port={} cmd={:#x} lba={} TFES error (PxIS={:#x} PxTFD={:#x})",
                    self.port,
                    cmd,
                    lba,
                    is,
                    tfd
                );
                return Err(Errno::Fault);
            }
            if (self.prd32(PX_CI) & 1) == 0 {
                break;
            }
            if tsc_expired(io_deadline) {
                arch_x86_64::serial_println!(
                    "[ahci] port={} cmd={:#x} lba={} timeout (PxCI={:#x} PxTFD={:#x})",
                    self.port,
                    cmd,
                    lba,
                    self.prd32(PX_CI),
                    self.prd32(PX_TFD)
                );
                return Err(Errno::Busy);
            }
            core::hint::spin_loop();
        }
        fence(Ordering::SeqCst);

        let tfd = self.prd32(PX_TFD);
        let is = self.prd32(PX_IS);
        self.pwr32(PX_IS, 0xFFFF_FFFF);
        if (is & PX_IS_TFES) != 0 || (tfd & (TFD_ERR | TFD_DF)) != 0 {
            arch_x86_64::serial_println!(
                "[ahci] port={} cmd={:#x} lba={} failed (PxTFD={:#x} PxIS={:#x})",
                self.port,
                cmd,
                lba,
                tfd,
                is
            );
            return Err(Errno::Fault);
        }
        Ok(())
    }

    fn free_dma(self) {
        stop_port(self.port_va);
        free_page(self.clb_pa);
        free_page(self.fb_pa);
        free_page(self.ctba_pa);
        free_page(self.data_pa);
        if self.bulk_pa != 0 {
            free_contiguous(self.bulk_pa, BULK_PAGES);
        }
    }
}

/// Enumerate PCIe ECAM / PCI buses for AHCI controllers (`01:06:01`), perform `BOHC` handoff,
/// scan implemented SATA ports (`PxSIG == 0x0000_0101`), identify drives, and bind the active
/// SATA disk (preferring a drive with a verified `HVOSAHCI` header if multiple SATA drives exist).
pub fn init(hhdm: u64) -> bool {
    let flags = crate::boot::boot_flags();
    let hypervisor = arch_x86_64::cpu::is_hypervisor();

    let mut ctrls = [(0u8, 0u8, 0u8, 0u16, 0u16, 0u64); 4];
    let n_ctrls = scan_pci_ahci(&mut ctrls);
    if n_ctrls == 0 {
        return false;
    }

    let mut chosen: Option<AhciPort> = None;

    for &(bus, dev, func, vendor, device, abar_pa) in &ctrls[..n_ctrls] {
        // Enable Memory Space (bit 1), Bus Master (bit 2), and disable legacy INTx (bit 10).
        let cmd = crate::pci::host_cfg_read(bus, dev, func, 0x04);
        crate::pci::host_cfg_write(bus, dev, func, 0x04, (cmd | 0x0006 | (1 << 10)) & !0x1u32);

        if !crate::nvme::map_mmio_2m(hhdm, abar_pa)
            || !crate::nvme::map_mmio_2m(hhdm, abar_pa + 0x2000)
        {
            arch_x86_64::serial_println!(
                "[ahci] {:02x}:{:02x}.{} failed to map ABAR {:#x}",
                bus,
                dev,
                func,
                abar_pa
            );
            continue;
        }
        let abar_va = (hhdm + abar_pa) as usize;
        let cap = hba_rd32(abar_va, REG_CAP);
        let vs = hba_rd32(abar_va, REG_VS);
        let cap2 = hba_rd32(abar_va, REG_CAP2);
        let s64a = (cap & CAP_S64A) != 0;

        // Perform BIOS/OS Handoff (BOHC) when supported (AHCI >= 1.2 & CAP2.BOH == 1).
        if vs >= 0x0001_0200 && (cap2 & CAP2_BOH) != 0 {
            bohc_handoff(abar_va, bus, dev, func);
        }

        // Enable AHCI mode (GHC.AE = 1) and keep interrupts disabled (GHC.IE = 0) for polling.
        let ghc = hba_rd32(abar_va, REG_GHC);
        hba_wr32(abar_va, REG_GHC, (ghc | GHC_AE) & !GHC_IE);
        hba_wr32(abar_va, REG_IS, 0xFFFF_FFFF);

        let pi = hba_rd32(abar_va, REG_PI);
        for port in 0..32u8 {
            if (pi & (1u32 << port)) == 0 {
                continue;
            }
            let port_va = abar_va + PORT_BASE + usize::from(port) * PORT_STRIDE;
            let mut ssts = port_rd32(port_va, PX_SSTS);
            let det = ssts & 0x0F;
            if det != 3 {
                continue;
            }
            let mut ipm = (ssts >> 8) & 0x0F;
            if ipm != 1 {
                // Attempt to wake link from Partial/Slumber into Active state.
                let pxcmd = port_rd32(port_va, PX_CMD);
                port_wr32(
                    port_va,
                    PX_CMD,
                    (pxcmd & !PX_CMD_ICC_MASK) | PX_CMD_ICC_ACTIVE,
                );
                let wake_dl = tsc_deadline_ms(50);
                while !tsc_expired(wake_dl) {
                    ssts = port_rd32(port_va, PX_SSTS);
                    ipm = (ssts >> 8) & 0x0F;
                    if ipm == 1 {
                        break;
                    }
                    core::hint::spin_loop();
                }
                if ipm != 1 {
                    continue;
                }
            }
            let sig = port_rd32(port_va, PX_SIG);
            if sig != SATA_SIG_ATA {
                continue;
            }

            let Some(mut cand) = probe_sata_port(
                hhdm, bus, dev, func, vendor, device, vs, pi, abar_pa, port_va, port, s64a,
            ) else {
                continue;
            };

            let mut lba0 = [0u8; SECTOR];
            let has_hvos_magic = cand
                .read_lba0_raw(&mut lba0)
                .map(|()| verify_hvos_disk_header(&lba0))
                .unwrap_or(false);
            cand.has_hvos_magic = has_hvos_magic;

            let hv_abi::boot_policy::AhciProbeAction::Bind {
                safe_ro,
                hard_locked_ro,
                allow_persist_slots,
                reason,
            } = hv_abi::boot_policy::decide_ahci_policy(hv_abi::boot_policy::AhciPolicyInput {
                hypervisor,
                has_hvos_magic,
                flags,
            });
            cand.safe_ro = safe_ro;
            cand.hard_locked_ro = hard_locked_ro;
            cand.allow_persist_slots = allow_persist_slots;

            let mib = cand.identify.sectors / 2048;
            arch_x86_64::serial_println!(
                "[ahci] {:02x}:{:02x}.{} {:04x}:{:04x} abar={:#x} vs={:#x} port={} model=\"{}\" serial=\"{}\" sectors={} ({} MiB) safe_ro={} magic={} ({})",
                bus,
                dev,
                func,
                vendor,
                device,
                abar_pa,
                vs,
                port,
                cand.identify.model_str(),
                cand.identify.serial_str(),
                cand.identify.sectors,
                mib,
                u8::from(cand.safe_ro),
                u8::from(cand.has_hvos_magic),
                reason,
            );
            crate::fb::early_log_args(format_args!(
                "[ahci] {:02x}:{:02x}.{} port={} \"{}\" {} MiB safe_ro={} magic={}",
                bus,
                dev,
                func,
                port,
                cand.identify.model_str(),
                mib,
                u8::from(cand.safe_ro),
                u8::from(cand.has_hvos_magic),
            ));

            match chosen {
                None => chosen = Some(cand),
                Some(ref cur) if !cur.has_hvos_magic && cand.has_hvos_magic => {
                    if let Some(old) = chosen.replace(cand) {
                        old.free_dma();
                    }
                }
                Some(_) => {
                    cand.free_dma();
                }
            }
        }
    }

    if let Some(p) = chosen {
        if p.allow_persist_slots && !p.safe_ro && (!hypervisor || flags.force_safe_ro) {
            arch_x86_64::serial_println!(
                "[ahci] formatted HVOSAHCI disk detected: persistent disk slots enabled in safe mode (port={}, model=\"{}\")",
                p.port,
                p.identify.model_str(),
            );
        }
        *AHCI.lock() = Some(p);
        true
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn probe_sata_port(
    hhdm: u64,
    bus: u8,
    dev: u8,
    func: u8,
    vendor: u16,
    device: u16,
    version: u32,
    ports_impl: u32,
    abar_pa: u64,
    port_va: usize,
    port: u8,
    s64a: bool,
) -> Option<AhciPort> {
    if !stop_port(port_va) {
        arch_x86_64::serial_println!("[ahci] port={} failed to stop command engine", port);
        return None;
    }

    let clb_pa = alloc_zero_page(hhdm)?;
    let fb_pa = match alloc_zero_page(hhdm) {
        Some(pa) => pa,
        None => {
            free_page(clb_pa);
            return None;
        }
    };
    let ctba_pa = match alloc_zero_page(hhdm) {
        Some(pa) => pa,
        None => {
            free_page(clb_pa);
            free_page(fb_pa);
            return None;
        }
    };
    let data_pa = match alloc_zero_page(hhdm) {
        Some(pa) => pa,
        None => {
            free_page(clb_pa);
            free_page(fb_pa);
            free_page(ctba_pa);
            return None;
        }
    };

    if !s64a && (clb_pa | fb_pa | ctba_pa | data_pa) > u64::from(u32::MAX) {
        arch_x86_64::serial_println!("[ahci] port={} HBA lacks S64A for DMA buffers", port);
        free_page(clb_pa);
        free_page(fb_pa);
        free_page(ctba_pa);
        free_page(data_pa);
        return None;
    }

    port_wr32(port_va, PX_CLB, clb_pa as u32);
    port_wr32(
        port_va,
        PX_CLBU,
        if s64a { (clb_pa >> 32) as u32 } else { 0 },
    );
    port_wr32(port_va, PX_FB, fb_pa as u32);
    port_wr32(port_va, PX_FBU, if s64a { (fb_pa >> 32) as u32 } else { 0 });
    port_wr32(port_va, PX_IE, 0);
    port_wr32(port_va, PX_IS, 0xFFFF_FFFF);
    port_wr32(port_va, PX_SERR, 0xFFFF_FFFF);
    fence(Ordering::SeqCst);

    if !start_port(port_va) {
        arch_x86_64::serial_println!("[ahci] port={} failed to start command engine", port);
        stop_port(port_va);
        free_page(clb_pa);
        free_page(fb_pa);
        free_page(ctba_pa);
        free_page(data_pa);
        return None;
    }

    let (bulk_pa, bulk_va) = match alloc_zero_contiguous(hhdm, BULK_PAGES) {
        Some(pa) if s64a || pa + BULK_BYTES as u64 <= u64::from(u32::MAX) => {
            (pa, (hhdm + pa) as *mut u8)
        }
        Some(pa) => {
            free_contiguous(pa, BULK_PAGES);
            (0, core::ptr::null_mut())
        }
        None => (0, core::ptr::null_mut()),
    };

    let mut cand = AhciPort {
        bus,
        dev,
        func,
        vendor,
        device,
        version,
        ports_impl,
        abar_pa,
        port_va,
        port,
        s64a,
        identify: IdentifyInfo {
            model: [0; 40],
            model_len: 0,
            serial: [0; 20],
            serial_len: 0,
            sectors: 0,
            lba48: false,
            logical_sector_bytes: 512,
        },
        safe_ro: true,
        hard_locked_ro: false,
        has_hvos_magic: false,
        allow_persist_slots: false,
        clb_pa,
        clb_va: (hhdm + clb_pa) as *mut AhciCmdHeader,
        fb_pa,
        ctba_pa,
        ctba_va: (hhdm + ctba_pa) as *mut u8,
        data_pa,
        data_va: (hhdm + data_pa) as *mut u8,
        bulk_pa,
        bulk_va,
    };

    // Issue ATA IDENTIFY DEVICE (0xEC).
    if let Err(e) = cand.submit_cmd(ATA_CMD_IDENTIFY, 0, 0, 0, cand.data_pa, SECTOR, false) {
        arch_x86_64::serial_println!("[ahci] port={} IDENTIFY DEVICE failed: {:?}", port, e);
        cand.free_dma();
        return None;
    }
    let mut id_buf = [0u8; SECTOR];
    // SAFETY: `cand.data_va` holds the 512-byte IDENTIFY DEVICE DMA response.
    unsafe { core::ptr::copy_nonoverlapping(cand.data_va, id_buf.as_mut_ptr(), SECTOR) };
    let info = parse_identify_device(&id_buf);
    if info.sectors == 0 || info.logical_sector_bytes != SECTOR as u32 {
        arch_x86_64::serial_println!(
            "[ahci] port={} unsupported SATA geometry (sectors={}, lba_bytes={})",
            port,
            info.sectors,
            info.logical_sector_bytes
        );
        cand.free_dma();
        return None;
    }
    cand.identify = info;
    Some(cand)
}

fn bohc_handoff(abar_va: usize, bus: u8, dev: u8, func: u8) {
    let bohc = hba_rd32(abar_va, REG_BOHC);
    if (bohc & BOHC_BOS) == 0 {
        return;
    }
    hba_wr32(abar_va, REG_BOHC, bohc | BOHC_OOS);
    let dl1 = tsc_deadline_ms(25);
    while !tsc_expired(dl1) {
        if (hba_rd32(abar_va, REG_BOHC) & BOHC_BOS) == 0 {
            arch_x86_64::serial_println!("[ahci] {:02x}:{:02x}.{} BOHC handoff ok", bus, dev, func);
            return;
        }
        core::hint::spin_loop();
    }
    // Spec §10.6.3: if BIOS is still busy (BB=1) or BOS=1, allow up to 2 seconds.
    let dl2 = tsc_deadline_ms(2_000);
    while !tsc_expired(dl2) {
        let cur = hba_rd32(abar_va, REG_BOHC);
        if (cur & (BOHC_BOS | BOHC_BB)) == 0 {
            arch_x86_64::serial_println!("[ahci] {:02x}:{:02x}.{} BOHC handoff ok", bus, dev, func);
            return;
        }
        core::hint::spin_loop();
    }
    arch_x86_64::serial_println!(
        "[ahci] {:02x}:{:02x}.{} BOHC handoff timeout (BOHC={:#x})",
        bus,
        dev,
        func,
        hba_rd32(abar_va, REG_BOHC)
    );
}

fn stop_port(port_va: usize) -> bool {
    let mut cmd = port_rd32(port_va, PX_CMD);
    cmd &= !PX_CMD_ST;
    port_wr32(port_va, PX_CMD, cmd);
    let dl1 = tsc_deadline_ms(500);
    while (port_rd32(port_va, PX_CMD) & PX_CMD_CR) != 0 {
        if tsc_expired(dl1) {
            return false;
        }
        core::hint::spin_loop();
    }
    cmd = port_rd32(port_va, PX_CMD);
    cmd &= !PX_CMD_FRE;
    port_wr32(port_va, PX_CMD, cmd);
    let dl2 = tsc_deadline_ms(500);
    while (port_rd32(port_va, PX_CMD) & PX_CMD_FR) != 0 {
        if tsc_expired(dl2) {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

fn start_port(port_va: usize) -> bool {
    let dl1 = tsc_deadline_ms(500);
    while (port_rd32(port_va, PX_CMD) & PX_CMD_CR) != 0 {
        if tsc_expired(dl1) {
            return false;
        }
        core::hint::spin_loop();
    }
    let cmd = port_rd32(port_va, PX_CMD);
    port_wr32(port_va, PX_CMD, cmd | PX_CMD_FRE);
    let dl2 = tsc_deadline_ms(500);
    while (port_rd32(port_va, PX_TFD) & (TFD_BSY | TFD_DRQ)) != 0 {
        if tsc_expired(dl2) {
            break;
        }
        core::hint::spin_loop();
    }
    let cmd2 = port_rd32(port_va, PX_CMD);
    port_wr32(port_va, PX_CMD, cmd2 | PX_CMD_FRE | PX_CMD_ST);
    true
}

fn scan_pci_ahci(out: &mut [(u8, u8, u8, u16, u16, u64)]) -> usize {
    let (mcfg_base, start_bus, end_bus) = crate::pci::host_ecam_range();
    let max_bus = if mcfg_base != 0 { end_bus } else { 255 };
    let min_bus = if mcfg_base != 0 { start_bus } else { 0 };
    let mut n = 0usize;
    for bus in min_bus..=max_bus {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let id = crate::pci::host_cfg_read(bus, dev, func, 0x00);
                if id == 0xFFFF_FFFF || (id & 0xFFFF) == 0xFFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                let class_reg = crate::pci::host_cfg_read(bus, dev, func, 0x08);
                let class = (class_reg >> 24) & 0xFF;
                let subclass = (class_reg >> 16) & 0xFF;
                let prog_if = (class_reg >> 8) & 0xFF;
                if class == 0x01 && subclass == 0x06 && prog_if == 0x01 {
                    // AHCI ABAR lives at BAR5 (PCI config offset 0x24, 32-bit MMIO).
                    let bar5 = crate::pci::host_cfg_read(bus, dev, func, 0x24);
                    if (bar5 & 1) == 0 {
                        let abar_pa = u64::from(bar5 & !0xFu32);
                        if abar_pa != 0 && n < out.len() {
                            out[n] = (
                                bus,
                                dev,
                                func,
                                (id & 0xFFFF) as u16,
                                (id >> 16) as u16,
                                abar_pa,
                            );
                            n += 1;
                            if n == out.len() {
                                return n;
                            }
                        }
                    }
                }
                if func == 0 {
                    let hdr = (crate::pci::host_cfg_read(bus, dev, 0, 0x0C) >> 16) & 0xFF;
                    if (hdr & 0x80) == 0 {
                        break;
                    }
                }
            }
        }
    }
    n
}

fn hba_rd32(abar_va: usize, off: usize) -> u32 {
    // SAFETY: `abar_va + off` is inside the uncached ABAR MMIO mapping.
    unsafe { read_volatile((abar_va + off) as *const u32) }
}

fn hba_wr32(abar_va: usize, off: usize, v: u32) {
    // SAFETY: `abar_va + off` is inside the uncached ABAR MMIO mapping.
    unsafe { write_volatile((abar_va + off) as *mut u32, v) }
}

fn port_rd32(port_va: usize, off: usize) -> u32 {
    // SAFETY: `port_va + off` is inside the uncached ABAR port MMIO block.
    unsafe { read_volatile((port_va + off) as *const u32) }
}

fn port_wr32(port_va: usize, off: usize, v: u32) {
    // SAFETY: `port_va + off` is inside the uncached ABAR port MMIO block.
    unsafe { write_volatile((port_va + off) as *mut u32, v) }
}

fn alloc_zero_page(hhdm: u64) -> Option<u64> {
    let pa = crate::memory::FRAMES.lock().as_mut()?.alloc()?;
    // SAFETY: `pa` is a freshly allocated 4 KiB physical frame reachable through `hhdm`.
    unsafe { core::ptr::write_bytes((hhdm + pa) as *mut u8, 0, PAGE) };
    Some(pa)
}

fn free_page(pa: u64) {
    if let Some(frames) = crate::memory::FRAMES.lock().as_mut() {
        let _ = frames.free(pa);
    }
}

fn alloc_zero_contiguous(hhdm: u64, pages: u64) -> Option<u64> {
    let pa = crate::memory::FRAMES
        .lock()
        .as_mut()?
        .alloc_contiguous(pages, 1)?;
    // SAFETY: `pa` is a freshly allocated contiguous `pages`-page physical run reachable via `hhdm`.
    unsafe { core::ptr::write_bytes((hhdm + pa) as *mut u8, 0, pages as usize * PAGE) };
    Some(pa)
}

fn free_contiguous(pa: u64, pages: u64) {
    if let Some(frames) = crate::memory::FRAMES.lock().as_mut() {
        let _ = frames.free_contiguous(pa, pages);
    }
}

fn tsc_deadline_ms(ms: u64) -> u64 {
    let khz = u64::from(crate::cpuid::tsc_khz().max(1_000_000));
    arch_x86_64::cpu::rdtsc().wrapping_add(ms.saturating_mul(khz))
}

fn tsc_expired(deadline: u64) -> bool {
    (arch_x86_64::cpu::rdtsc().wrapping_sub(deadline) as i64) >= 0
}
