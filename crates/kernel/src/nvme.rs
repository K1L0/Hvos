//! Bare-metal PCIe NVMe 1.4/2.0 storage controller driver (card 26.2).
//!
//! Scans PCI configuration space (`0x0CF8`/`0x0CFC`) for a mass-storage NVMe controller
//! (`class=0x01`, `subclass=0x08`, `prog_if=0x02`), maps BAR0 MMIO uncached through the HHDM,
//! resets and initializes the Admin + I/O Submission/Completion queues (polled via CQE phase bits),
//! identifies Controller & Namespace 1, and exposes synchronous 512-byte sector `read`/`write`/
//! `flush` operations for `host_blk` (`Hc::HostBlkIo`).
//!
//! All DMA pages (ASQ, ACQ, IOSQ, IOCQ, and one 4 KiB bounce buffer) are allocated once during
//! [`init`] at boot and retained for the lifetime of the hypervisor so runtime I/O never changes
//! the free-frame count.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use hv_abi::Errno;

use crate::smp::IrqSpinLock;

const PCI_CONFIG_ADDR: u16 = 0x0CF8;
const PCI_CONFIG_DATA: u16 = 0x0CFC;

// NVMe controller MMIO register offsets (BAR0).
const REG_CAP: usize = 0x0000;
const REG_VS: usize = 0x0008;
const REG_CC: usize = 0x0014;
const REG_CSTS: usize = 0x001C;
const REG_AQA: usize = 0x0024;
const REG_ASQ: usize = 0x0028;
const REG_ACQ: usize = 0x0030;
const REG_DBL_BASE: usize = 0x1000;

const CC_EN: u32 = 1 << 0;
const CC_IOSQES_64B: u32 = 6 << 16;
const CC_IOCQES_16B: u32 = 4 << 20;

const CSTS_RDY: u32 = 1 << 0;
const CSTS_CFS: u32 = 1 << 1;

// Admin opcodes.
const ADMIN_CREATE_IO_SQ: u8 = 0x01;
const ADMIN_CREATE_IO_CQ: u8 = 0x05;
const ADMIN_IDENTIFY: u8 = 0x06;

// NVM I/O opcodes.
const NVM_FLUSH: u8 = 0x00;
const NVM_WRITE: u8 = 0x01;
const NVM_READ: u8 = 0x02;

const SECTOR: usize = 512;
const PAGE: usize = 4096;
const MAX_SECTORS: usize = PAGE / SECTOR;
const ADMIN_Q_DEPTH: u16 = 16;
const IO_Q_DEPTH: u16 = 32;
const SPIN_BUDGET: u32 = 50_000_000;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvmeSqe {
    cdw0: u32,
    nsid: u32,
    rsvd: [u32; 2],
    mptr: u64,
    prp1: u64,
    prp2: u64,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
    cdw13: u32,
    cdw14: u32,
    cdw15: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvmeCqe {
    dw0: u32,
    dw1: u32,
    sq_head: u16,
    sq_id: u16,
    cid: u16,
    status: u16,
}

struct QueuePair {
    qid: u16,
    depth: u16,
    sq_va: *mut NvmeSqe,
    cq_va: *mut NvmeCqe,
    sq_tail: u16,
    cq_head: u16,
    cq_phase: u16,
    next_cid: u16,
}

struct NvmeCtrl {
    bar0_va: usize,
    dstrd_bytes: usize,
    /// Namespace 1 LBA size in bytes (512 or 4096).
    lba_bytes: usize,
    /// Namespace 1 capacity expressed in 512-byte sectors.
    sectors_512: u64,
    /// Safe-probe read-only guard (card 35.0 / Batch 51): blocks writes with `-EPERM` unless
    /// unlocked; always defaults `true` on bare metal (`hypervisor=false`).
    safe_ro: bool,
    /// Hard read-only lock (`hvos_safe_ro=1` cmdline): also refuses runtime format/unlock.
    hard_locked_ro: bool,
    /// Whether LBA 0 carries the `HVOSNVME` signature header.
    has_hvos_magic: bool,
    admin: QueuePair,
    io: QueuePair,
    /// 4 KiB DMA bounce buffer (virtual and physical).
    data_va: *mut u8,
    data_pa: u64,
}

// SAFETY: `NvmeCtrl` owns its DMA pages for the life of the hypervisor and is only
// accessed while holding the `NVME` `IrqSpinLock`.
unsafe impl Send for NvmeCtrl {}

static NVME: IrqSpinLock<Option<NvmeCtrl>> = IrqSpinLock::new(None);

/// Whether a bare-metal PCIe NVMe controller was found and initialized.
pub fn present() -> bool {
    NVME.lock().is_some()
}

/// Namespace 1 capacity in 512-byte sectors.
pub fn sectors() -> Option<u64> {
    NVME.lock().as_ref().map(|c| c.sectors_512)
}

/// Read `buf.len() / 512` sectors starting at `sector` (multiple of 512, <= 4096 bytes).
pub fn read(sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
    let mut g = NVME.lock();
    let c = g.as_mut().ok_or(Errno::NoSys)?;
    c.check(sector, buf.len())?;
    if c.lba_bytes == SECTOR {
        let nlb = (buf.len() / SECTOR) as u32;
        c.io_rw(NVM_READ, sector, nlb)?;
        // SAFETY: `data_va` is a 4 KiB DMA page owned by `NvmeCtrl`, `buf.len() <= 4096`,
        // and the controller completed the DMA transfer before `io_rw` returned `Ok`.
        unsafe { core::ptr::copy_nonoverlapping(c.data_va, buf.as_mut_ptr(), buf.len()) };
        Ok(())
    } else if c.lba_bytes == PAGE {
        let count = buf.len() / SECTOR;
        for i in 0..count {
            let s = sector + i as u64;
            let lba = s / 8;
            let off = ((s % 8) as usize) * SECTOR;
            c.io_rw(NVM_READ, lba, 1)?;
            // SAFETY: `off + SECTOR <= PAGE`, `i * SECTOR + SECTOR <= buf.len()`.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    c.data_va.add(off),
                    buf.as_mut_ptr().add(i * SECTOR),
                    SECTOR,
                );
            }
        }
        Ok(())
    } else {
        Err(Errno::NoSys)
    }
}

/// Write `buf.len() / 512` sectors starting at `sector` (multiple of 512, <= 4096 bytes).
pub fn write(sector: u64, buf: &[u8]) -> Result<(), Errno> {
    let mut g = NVME.lock();
    let c = g.as_mut().ok_or(Errno::NoSys)?;
    c.check(sector, buf.len())?;
    if c.safe_ro {
        arch_x86_64::serial_println!(
            "[nvme] blocked write (safe_ro=1) lba={} count={} (HVOS_NVME_SAFEGUARD_BLOCKED; run nvme-format-hvos --confirm)",
            sector,
            buf.len() / SECTOR
        );
        crate::fb::early_log_warn(format_args!(
            "[nvme] blocked write (safe_ro=1) lba={} count={}",
            sector,
            buf.len() / SECTOR
        ));
        return Err(Errno::Perm);
    }
    c.write_raw(sector, buf)
}

/// Query safe-probe guard status bitflags for the NVMe namespace, or `None` if no NVMe controller.
pub fn safeguard_status() -> Option<u64> {
    let g = NVME.lock();
    let c = g.as_ref()?;
    let mut flags = hv_abi::HOST_BLK_FLAG_IS_NVME;
    if c.safe_ro {
        flags |= hv_abi::HOST_BLK_FLAG_SAFE_RO;
    }
    if c.has_hvos_magic {
        flags |= hv_abi::HOST_BLK_FLAG_HAS_MAGIC;
    }
    Some(flags)
}

/// Write the 512-byte `HVOSNVME` signature header to LBA 0, flush, and clear `safe_ro`.
pub fn format_hvos() -> Result<(), Errno> {
    let mut g = NVME.lock();
    let c = g.as_mut().ok_or(Errno::NoSys)?;
    if c.hard_locked_ro {
        arch_x86_64::serial_println!(
            "[nvme] blocked write (safe_ro=1) format refused (cmdline hvos_safe_ro=1)"
        );
        return Err(Errno::Perm);
    }
    let mut hdr = [0u8; SECTOR];
    hdr[0..8].copy_from_slice(&hv_abi::HVOS_NVME_MAGIC);
    hdr[8..12].copy_from_slice(&1u32.to_le_bytes()); // format version 1
    hdr[12..16].copy_from_slice(&0u32.to_le_bytes()); // flags
    hdr[16..24].copy_from_slice(&c.sectors_512.to_le_bytes());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in &hdr[0..24] {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hdr[24..32].copy_from_slice(&hash.to_le_bytes());

    let prev_ro = c.safe_ro;
    c.safe_ro = false;
    if let Err(e) = c.write_raw(0, &hdr) {
        c.safe_ro = prev_ro;
        return Err(e);
    }
    let sqe = NvmeSqe {
        cdw0: u32::from(NVM_FLUSH),
        nsid: 1,
        ..Default::default()
    };
    if let Err(e) = c.submit_io(sqe) {
        c.safe_ro = prev_ro;
        return Err(e);
    }
    c.has_hvos_magic = true;
    c.safe_ro = false;
    arch_x86_64::serial_println!(
        "[nvme] formatted LBA 0 with HVOSNVME header (sectors={}, safe_ro=0)",
        c.sectors_512
    );
    Ok(())
}

/// Toggle `safe_ro` on the NVMe namespace. Clearing `safe_ro` requires either the `HVOSNVME`
/// signature on LBA 0 or an explicit `unsafe_override` (`--unsafe-nvme`), and is always refused
/// when `hvos_safe_ro=1` was passed on the kernel command line.
pub fn set_safe_ro(enable: bool, unsafe_override: bool) -> Result<(), Errno> {
    let mut g = NVME.lock();
    let c = g.as_mut().ok_or(Errno::NoSys)?;
    if enable {
        c.safe_ro = true;
        return Ok(());
    }
    if c.hard_locked_ro {
        arch_x86_64::serial_println!(
            "[nvme] blocked write (safe_ro=1) unlock refused (cmdline hvos_safe_ro=1)"
        );
        return Err(Errno::Perm);
    }
    if c.has_hvos_magic || unsafe_override {
        c.safe_ro = false;
        return Ok(());
    }
    Err(Errno::Perm)
}

/// Flush the NVMe controller volatile write cache on Namespace 1.
pub fn flush() -> Result<(), Errno> {
    let mut g = NVME.lock();
    let c = g.as_mut().ok_or(Errno::NoSys)?;
    let sqe = NvmeSqe {
        cdw0: u32::from(NVM_FLUSH),
        nsid: 1,
        ..Default::default()
    };
    c.submit_io(sqe)
}

impl NvmeCtrl {
    fn check(&self, sector: u64, len: usize) -> Result<(), Errno> {
        let n = (len / SECTOR) as u64;
        if len == 0 || len % SECTOR != 0 || len / SECTOR > MAX_SECTORS {
            return Err(Errno::Inval);
        }
        match sector.checked_add(n) {
            Some(end) if end <= self.sectors_512 => Ok(()),
            _ => Err(Errno::Inval),
        }
    }

    fn rd32(&self, off: usize) -> u32 {
        // SAFETY: `bar0_va + off` is inside the uncached BAR0 MMIO mapping.
        unsafe { read_volatile((self.bar0_va + off) as *const u32) }
    }

    fn wr32(&self, off: usize, v: u32) {
        // SAFETY: `bar0_va + off` is inside the uncached BAR0 MMIO mapping.
        unsafe { write_volatile((self.bar0_va + off) as *mut u32, v) }
    }

    fn rd64(&self, off: usize) -> u64 {
        let lo = u64::from(self.rd32(off));
        let hi = u64::from(self.rd32(off + 4));
        lo | (hi << 32)
    }

    fn wr64(&self, off: usize, v: u64) {
        self.wr32(off, v as u32);
        self.wr32(off + 4, (v >> 32) as u32);
    }

    fn submit_on(
        bar0_va: usize,
        dstrd_bytes: usize,
        q: &mut QueuePair,
        mut sqe: NvmeSqe,
    ) -> Result<u32, Errno> {
        let cid = q.next_cid;
        q.next_cid = q.next_cid.wrapping_add(1);
        sqe.cdw0 = (sqe.cdw0 & 0x0000_FFFF) | (u32::from(cid) << 16);

        let tail = q.sq_tail;
        // SAFETY: `tail < q.depth` and `q.sq_va` points to a 4 KiB page holding `q.depth` SQEs.
        unsafe { write_volatile(q.sq_va.add(usize::from(tail)), sqe) };
        fence(Ordering::SeqCst);

        q.sq_tail = (tail + 1) % q.depth;
        let sq_dbl = REG_DBL_BASE + (2 * usize::from(q.qid)) * dstrd_bytes;
        // SAFETY: `sq_dbl` is the NVMe Submission Queue Tail Doorbell inside BAR0 MMIO.
        unsafe { write_volatile((bar0_va + sq_dbl) as *mut u32, u32::from(q.sq_tail)) };

        // Poll CQ head until the phase tag matches `q.cq_phase`.
        let mut cqe = NvmeCqe::default();
        let mut done = false;
        for _ in 0..SPIN_BUDGET {
            fence(Ordering::SeqCst);
            // SAFETY: `q.cq_head < q.depth` and `q.cq_va` points to a 4 KiB page holding `q.depth` CQEs.
            let entry = unsafe { read_volatile(q.cq_va.add(usize::from(q.cq_head))) };
            if (entry.status & 1) == q.cq_phase {
                cqe = entry;
                done = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !done {
            return Err(Errno::Busy);
        }

        q.cq_head += 1;
        if q.cq_head >= q.depth {
            q.cq_head = 0;
            q.cq_phase ^= 1;
        }
        let cq_dbl = REG_DBL_BASE + (2 * usize::from(q.qid) + 1) * dstrd_bytes;
        // SAFETY: `cq_dbl` is the NVMe Completion Queue Head Doorbell inside BAR0 MMIO.
        unsafe { write_volatile((bar0_va + cq_dbl) as *mut u32, u32::from(q.cq_head)) };

        let sc = cqe.status >> 1;
        if sc != 0 || cqe.cid != cid {
            return Err(Errno::Inval);
        }
        Ok(cqe.dw0)
    }

    fn submit_admin(&mut self, sqe: NvmeSqe) -> Result<u32, Errno> {
        Self::submit_on(self.bar0_va, self.dstrd_bytes, &mut self.admin, sqe)
    }

    fn submit_io(&mut self, sqe: NvmeSqe) -> Result<(), Errno> {
        if (sqe.cdw0 & 0xFF) == u32::from(NVM_WRITE) && self.safe_ro {
            arch_x86_64::serial_println!("[nvme] blocked write (safe_ro=1)");
            return Err(Errno::Perm);
        }
        Self::submit_on(self.bar0_va, self.dstrd_bytes, &mut self.io, sqe)?;
        Ok(())
    }

    fn write_raw(&mut self, sector: u64, buf: &[u8]) -> Result<(), Errno> {
        if self.lba_bytes == SECTOR {
            let nlb = (buf.len() / SECTOR) as u32;
            // SAFETY: `data_va` is a 4 KiB DMA page owned by `NvmeCtrl` and idle between requests.
            unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), self.data_va, buf.len()) };
            self.io_rw(NVM_WRITE, sector, nlb)
        } else if self.lba_bytes == PAGE {
            let count = buf.len() / SECTOR;
            for i in 0..count {
                let s = sector + i as u64;
                let lba = s / 8;
                let off = ((s % 8) as usize) * SECTOR;
                self.io_rw(NVM_READ, lba, 1)?;
                // SAFETY: `off + SECTOR <= PAGE`, `i * SECTOR + SECTOR <= buf.len()`.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        buf.as_ptr().add(i * SECTOR),
                        self.data_va.add(off),
                        SECTOR,
                    );
                }
                self.io_rw(NVM_WRITE, lba, 1)?;
            }
            Ok(())
        } else {
            Err(Errno::NoSys)
        }
    }

    fn read_lba0_raw(&mut self, out: &mut [u8; SECTOR]) -> Result<(), Errno> {
        self.io_rw(NVM_READ, 0, 1)?;
        // SAFETY: `data_va` is a 4 KiB DMA page owned by `NvmeCtrl` and `io_rw` completed.
        unsafe { core::ptr::copy_nonoverlapping(self.data_va, out.as_mut_ptr(), SECTOR) };
        Ok(())
    }

    fn io_rw(&mut self, opcode: u8, slba: u64, nlb: u32) -> Result<(), Errno> {
        let sqe = NvmeSqe {
            cdw0: u32::from(opcode),
            nsid: 1,
            prp1: self.data_pa,
            cdw10: slba as u32,
            cdw11: (slba >> 32) as u32,
            cdw12: nlb.saturating_sub(1),
            ..Default::default()
        };
        self.submit_io(sqe)
    }
}

/// Probe PCI configuration space for a bare-metal NVMe controller (`01:08:02`) and initialize it.
/// Returns `true` if an NVMe controller was found and brought online.
pub fn init(hhdm: u64) -> bool {
    let flags = crate::boot::boot_flags();
    if flags.no_nvme {
        arch_x86_64::serial_println!(
            "[nvme] skipped (cmdline hvos_no_nvme=1): host NVMe probing disabled"
        );
        crate::fb::early_log_warn(format_args!(
            "[nvme] skipped (cmdline hvos_no_nvme=1) safe_ro=1"
        ));
        return false;
    }
    let Some((bus, dev, func, bar0_pa)) = find_nvme() else {
        return false;
    };
    if bar0_pa == 0 {
        arch_x86_64::serial_println!("[nvme] {:02x}:{:02x}.{} has zero BAR0", bus, dev, func);
        return false;
    }

    // Enable Bus Master (bit 2), Memory Space (bit 1), and disable legacy INTx (bit 10).
    let cmd = pci_read(bus, dev, func, 0x04);
    pci_write(bus, dev, func, 0x04, (cmd | 0x0006 | (1 << 10)) & !0x1u32);

    // Map BAR0 (16 KiB window) uncached through HHDM.
    if !map_mmio_2m(hhdm, bar0_pa) || !map_mmio_2m(hhdm, bar0_pa + 0x4000) {
        arch_x86_64::serial_println!("[nvme] failed to map BAR0 {:#x}", bar0_pa);
        return false;
    }
    let bar0_va = (hhdm + bar0_pa) as usize;

    let Some(asq_pa) = alloc_zero_page(hhdm) else {
        return false;
    };
    let Some(acq_pa) = alloc_zero_page(hhdm) else {
        return false;
    };
    let Some(iosq_pa) = alloc_zero_page(hhdm) else {
        return false;
    };
    let Some(iocq_pa) = alloc_zero_page(hhdm) else {
        return false;
    };
    let Some(data_pa) = alloc_zero_page(hhdm) else {
        return false;
    };

    let mut ctrl = NvmeCtrl {
        bar0_va,
        dstrd_bytes: 4,
        lba_bytes: SECTOR,
        sectors_512: 0,
        safe_ro: true,
        hard_locked_ro: flags.force_safe_ro,
        has_hvos_magic: false,
        admin: QueuePair {
            qid: 0,
            depth: ADMIN_Q_DEPTH,
            sq_va: (hhdm + asq_pa) as *mut NvmeSqe,
            cq_va: (hhdm + acq_pa) as *mut NvmeCqe,
            sq_tail: 0,
            cq_head: 0,
            cq_phase: 1,
            next_cid: 1,
        },
        io: QueuePair {
            qid: 1,
            depth: IO_Q_DEPTH,
            sq_va: (hhdm + iosq_pa) as *mut NvmeSqe,
            cq_va: (hhdm + iocq_pa) as *mut NvmeCqe,
            sq_tail: 0,
            cq_head: 0,
            cq_phase: 1,
            next_cid: 1,
        },
        data_va: (hhdm + data_pa) as *mut u8,
        data_pa,
    };

    let cap = ctrl.rd64(REG_CAP);
    let vs = ctrl.rd32(REG_VS);
    let dstrd = ((cap >> 32) & 0xF) as usize;
    let mqes = ((cap & 0xFFFF) as u16).saturating_add(1);
    ctrl.dstrd_bytes = 4usize << dstrd;
    ctrl.io.depth = IO_Q_DEPTH.min(mqes).max(2);

    // 1. Disable controller and wait for CSTS.RDY == 0.
    let cc_cur = ctrl.rd32(REG_CC);
    if cc_cur & CC_EN != 0 {
        ctrl.wr32(REG_CC, cc_cur & !CC_EN);
    }
    if !wait_rdy(&ctrl, false) {
        arch_x86_64::serial_println!("[nvme] controller reset timeout (CSTS.RDY stuck 1)");
        return false;
    }

    // 2. Program Admin Queue Attributes, Base Addresses, and enable controller.
    let aqa = (u32::from(ADMIN_Q_DEPTH - 1) << 16) | u32::from(ADMIN_Q_DEPTH - 1);
    ctrl.wr32(REG_AQA, aqa);
    ctrl.wr64(REG_ASQ, asq_pa);
    ctrl.wr64(REG_ACQ, acq_pa);
    ctrl.wr32(REG_CC, CC_IOCQES_16B | CC_IOSQES_64B | CC_EN);

    if !wait_rdy(&ctrl, true) {
        arch_x86_64::serial_println!(
            "[nvme] controller enable timeout (CSTS={:#x})",
            ctrl.rd32(REG_CSTS)
        );
        return false;
    }

    // 3. Identify Controller (CNS = 0x01).
    let id_ctrl = NvmeSqe {
        cdw0: u32::from(ADMIN_IDENTIFY),
        nsid: 0,
        prp1: data_pa,
        cdw10: 1,
        ..Default::default()
    };
    if let Err(e) = ctrl.submit_admin(id_ctrl) {
        arch_x86_64::serial_println!("[nvme] identify controller failed: {:?}", e);
        return false;
    }
    let mut ctrl_sn = [0u8; 20];
    let mut ctrl_mn = [0u8; 40];
    // SAFETY: `ctrl.data_va` holds the 4 KiB Identify Controller response (SN @ 4..24, MN @ 24..64).
    unsafe {
        core::ptr::copy_nonoverlapping(ctrl.data_va.add(4), ctrl_sn.as_mut_ptr(), ctrl_sn.len());
        core::ptr::copy_nonoverlapping(ctrl.data_va.add(24), ctrl_mn.as_mut_ptr(), ctrl_mn.len());
    }

    // 4. Identify Namespace 1 (NSID = 1, CNS = 0x00).
    // SAFETY: zero bounce buffer before Identify Namespace.
    unsafe { core::ptr::write_bytes(ctrl.data_va, 0, PAGE) };
    let id_ns = NvmeSqe {
        cdw0: u32::from(ADMIN_IDENTIFY),
        nsid: 1,
        prp1: data_pa,
        cdw10: 0,
        ..Default::default()
    };
    if let Err(e) = ctrl.submit_admin(id_ns) {
        arch_x86_64::serial_println!("[nvme] identify namespace 1 failed: {:?}", e);
        return false;
    }
    let mut ns_buf = [0u8; 256];
    // SAFETY: `ctrl.data_va` holds the 4 KiB Identify Namespace response.
    unsafe { core::ptr::copy_nonoverlapping(ctrl.data_va, ns_buf.as_mut_ptr(), ns_buf.len()) };
    let nsze = u64::from_le_bytes(ns_buf[0..8].try_into().unwrap());
    let flbas = (ns_buf[26] & 0x0F) as usize;
    let lbaf_off = 128 + flbas * 4;
    let lbaf = u32::from_le_bytes(ns_buf[lbaf_off..lbaf_off + 4].try_into().unwrap());
    let lbads = ((lbaf >> 16) & 0xFF) as u32;
    let lba_bytes = if (9..=12).contains(&lbads) {
        1usize << lbads
    } else {
        SECTOR
    };
    if nsze == 0 || (lba_bytes != SECTOR && lba_bytes != PAGE) {
        arch_x86_64::serial_println!(
            "[nvme] unsupported ns1 geometry: nsze={} lba_bytes={}",
            nsze,
            lba_bytes
        );
        return false;
    }
    ctrl.lba_bytes = lba_bytes;
    ctrl.sectors_512 = nsze.saturating_mul((lba_bytes / SECTOR) as u64);

    // 5. Create I/O Completion Queue (QID = 1, PC = 1, polled).
    let create_cq = NvmeSqe {
        cdw0: u32::from(ADMIN_CREATE_IO_CQ),
        prp1: iocq_pa,
        cdw10: (u32::from(ctrl.io.depth - 1) << 16) | 1,
        cdw11: 1, // PC = 1, IEN = 0
        ..Default::default()
    };
    if let Err(e) = ctrl.submit_admin(create_cq) {
        arch_x86_64::serial_println!("[nvme] create I/O CQ failed: {:?}", e);
        return false;
    }

    // 6. Create I/O Submission Queue (QID = 1, CQID = 1, PC = 1).
    let create_sq = NvmeSqe {
        cdw0: u32::from(ADMIN_CREATE_IO_SQ),
        prp1: iosq_pa,
        cdw10: (u32::from(ctrl.io.depth - 1) << 16) | 1,
        cdw11: (1 << 16) | 1, // CQID = 1, PC = 1
        ..Default::default()
    };
    if let Err(e) = ctrl.submit_admin(create_sq) {
        arch_x86_64::serial_println!("[nvme] create I/O SQ failed: {:?}", e);
        return false;
    }

    // 7. Physical NVMe Safe-Probe Guard (card 35.0 / Batch 51):
    //    Inspect LBA 0 read-only and apply the host-tested `boot_policy::decide_nvme_policy`
    //    (bare metal `hypervisor=false` always defaults `safe_ro=1`).
    let mut lba0 = [0u8; SECTOR];
    let mut has_hvos_magic = false;
    let mut is_qemu_ci = false;
    if ctrl.read_lba0_raw(&mut lba0).is_ok() {
        has_hvos_magic = lba0[0..8] == hv_abi::HVOS_NVME_MAGIC;
        is_qemu_ci = ctrl_mn.starts_with(b"QEMU NVMe")
            && ctrl_sn.starts_with(b"hvos")
            && lba0.iter().all(|&b| b == 0);
    }
    ctrl.has_hvos_magic = has_hvos_magic;
    let hypervisor = arch_x86_64::cpu::is_hypervisor();
    match hv_abi::boot_policy::decide_nvme_policy(hv_abi::boot_policy::NvmePolicyInput {
        hypervisor,
        has_hvos_magic,
        is_qemu_ci,
        flags,
    }) {
        hv_abi::boot_policy::NvmeProbeAction::Skip => {
            ctrl.safe_ro = true;
            ctrl.hard_locked_ro = true;
            return false;
        }
        hv_abi::boot_policy::NvmeProbeAction::Bind {
            safe_ro,
            hard_locked_ro,
            reason,
        } => {
            ctrl.safe_ro = safe_ro;
            ctrl.hard_locked_ro = hard_locked_ro;
            if safe_ro {
                arch_x86_64::serial_println!(
                    "[nvme] safe-probe guard active ({}): mounted read-only (safe_ro=1)",
                    reason
                );
            }
        }
    }

    arch_x86_64::serial_println!(
        "[nvme] {:02x}:{:02x}.{} bar0={:#x} vs={:#x} dstrd={} lba={}B sectors={} safe_ro={}",
        bus,
        dev,
        func,
        bar0_pa,
        vs,
        ctrl.dstrd_bytes,
        ctrl.lba_bytes,
        ctrl.sectors_512,
        u8::from(ctrl.safe_ro)
    );
    crate::fb::early_log_args(format_args!(
        "[nvme] safe_ro={} {:02x}:{:02x}.{} sectors={} magic={}",
        u8::from(ctrl.safe_ro),
        bus,
        dev,
        func,
        ctrl.sectors_512,
        u8::from(ctrl.has_hvos_magic),
    ));
    *NVME.lock() = Some(ctrl);
    true
}

fn wait_rdy(ctrl: &NvmeCtrl, want_rdy: bool) -> bool {
    for _ in 0..SPIN_BUDGET {
        let csts = ctrl.rd32(REG_CSTS);
        if csts & CSTS_CFS != 0 {
            return false;
        }
        if ((csts & CSTS_RDY) != 0) == want_rdy {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn alloc_zero_page(hhdm: u64) -> Option<u64> {
    let pa = crate::memory::FRAMES.lock().as_mut()?.alloc()?;
    // SAFETY: `pa` is a freshly allocated 4 KiB physical frame reachable through `hhdm`.
    unsafe { core::ptr::write_bytes((hhdm + pa) as *mut u8, 0, PAGE) };
    Some(pa)
}

/// Ensure the 2 MiB region containing `phys` is mapped uncached (`P | RW | PWT | PCD | PS | NX`)
/// at `hhdm + phys` in the active host page tables.
pub(crate) fn map_mmio_2m(hhdm: u64, phys: u64) -> bool {
    const P: u64 = 1;
    const RW: u64 = 1 << 1;
    const PWT: u64 = 1 << 3;
    const PCD: u64 = 1 << 4;
    const PS: u64 = 1 << 7;
    const NX: u64 = 1 << 63;
    const ADDR: u64 = 0x000F_FFFF_FFFF_F000;

    let va = hhdm + phys;
    // SAFETY: reading host CR3 is side-effect free at CPL 0.
    let mut table_pa = unsafe { arch_x86_64::cpu::read_cr3() } & ADDR;

    for sh in [39u32, 30] {
        let idx = (va >> sh) & 0x1FF;
        let entry_ptr = (hhdm + table_pa + idx * 8) as *mut u64;
        // SAFETY: `entry_ptr` points to a valid 8-byte page-table entry in HHDM.
        let mut e = unsafe { read_volatile(entry_ptr) };
        if e & P == 0 {
            let Some(new_pa) = alloc_zero_page(hhdm) else {
                return false;
            };
            e = new_pa | P | RW;
            // SAFETY: installing a new present intermediate page-table frame.
            unsafe { write_volatile(entry_ptr, e) };
        } else if e & PS != 0 {
            return true; // Already covered by a 1 GiB page.
        }
        table_pa = e & ADDR;
    }

    let idx = (va >> 21) & 0x1FF;
    let pde = (hhdm + table_pa + idx * 8) as *mut u64;
    // SAFETY: `pde` points to the L2 page directory entry for `va`; installing an uncached
    // 2 MiB MMIO mapping when absent (or refreshing attributes) is safe at boot.
    unsafe {
        if read_volatile(pde) & P == 0 {
            write_volatile(pde, (phys & !0x1F_FFFF) | P | RW | PWT | PCD | PS | NX);
            asm!("invlpg [{}]", in(reg) va, options(nostack));
        }
    }
    true
}

/// Scan PCI buses `0..8` for an NVMe controller (`class=0x01`, `subclass=0x08`, `prog_if=0x02`).
fn find_nvme() -> Option<(u8, u8, u8, u64)> {
    for bus in 0..8u8 {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let id = pci_read(bus, dev, func, 0x00);
                if id == 0xFFFF_FFFF || (id & 0xFFFF) == 0xFFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                let class_reg = pci_read(bus, dev, func, 0x08);
                let class = (class_reg >> 24) & 0xFF;
                let subclass = (class_reg >> 16) & 0xFF;
                let prog_if = (class_reg >> 8) & 0xFF;
                if class == 0x01 && subclass == 0x08 && prog_if == 0x02 {
                    let bar0_lo = pci_read(bus, dev, func, 0x10);
                    if bar0_lo & 1 != 0 {
                        continue; // NVMe BAR0 must be MMIO.
                    }
                    let bar0_pa = if (bar0_lo & 0x6) == 0x4 {
                        let bar0_hi = pci_read(bus, dev, func, 0x14);
                        (u64::from(bar0_hi) << 32) | u64::from(bar0_lo & !0xFu32)
                    } else {
                        u64::from(bar0_lo & !0xFu32)
                    };
                    return Some((bus, dev, func, bar0_pa));
                }
                if func == 0 {
                    let hdr = (pci_read(bus, dev, 0, 0x0C) >> 16) & 0xFF;
                    if hdr & 0x80 == 0 {
                        break;
                    }
                }
            }
        }
    }
    None
}

fn pci_addr(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    0x8000_0000
        | (u32::from(bus) << 16)
        | (u32::from(dev) << 11)
        | (u32::from(func) << 8)
        | u32::from(off & !3)
}

fn pci_read(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    // SAFETY: PCI configuration mechanism #1 ports 0x0CF8/0x0CFC are standard x86 I/O ports.
    unsafe {
        let v: u32;
        asm!("out dx, eax", in("dx") PCI_CONFIG_ADDR, in("eax") pci_addr(bus, dev, func, off), options(nomem, nostack));
        asm!("in eax, dx", out("eax") v, in("dx") PCI_CONFIG_DATA, options(nomem, nostack));
        v
    }
}

fn pci_write(bus: u8, dev: u8, func: u8, off: u8, val: u32) {
    // SAFETY: PCI configuration mechanism #1 ports 0x0CF8/0x0CFC are standard x86 I/O ports.
    unsafe {
        asm!("out dx, eax", in("dx") PCI_CONFIG_ADDR, in("eax") pci_addr(bus, dev, func, off), options(nomem, nostack));
        asm!("out dx, eax", in("dx") PCI_CONFIG_DATA, in("eax") val, options(nomem, nostack));
    }
}
