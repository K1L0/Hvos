//! Bare-metal PCIe Realtek RTL8125 (`10ec:8125`, 2.5GbE) polling Ethernet driver.
//!
//! Pure register/descriptor logic lives in `virtio_modern::r8125` (host unit-tested). This
//! module maps BAR2 MMIO uncached via HHDM, masks all interrupts (`IMR0_8125 = 0` plus PCI
//! `INTX_DISABLE`), resets the controller with a TSC-bounded timeout, sets up 32-entry RX and
//! TX DMA descriptor rings with 2048-byte packet buffers, clears `MISC.RXDV_GATED_EN`, and
//! exposes the same polling interface as `e1000e.rs` (`present`, `mac_addr`, `link_up`,
//! `send_frame`, `recv_frame`).
//!
//! All DMA pages are allocated once during [`init_from_pci`] at boot and retained for the life
//! of the hypervisor so runtime TX/RX never changes the free-frame count.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

use hv_abi::{Errno, HW_NIC_R8125, HostNetPciDev, HostNetRxDiag};
use virtio_modern::r8125::{
    BUF_SIZE, CFG1_PM_EN, CFG2_CLKREQ_EN, CFG5_ASPM_EN, CFG9346_LOCK, CFG9346_UNLOCK, CMD_RESET,
    CMD_RX_ENB, CMD_TX_ENB, DESC_COUNT, DESC_EOR, DESC_OWN, Desc, ISR0_RX_ACK_MASK,
    MCU_LINK_LIST_RDY, MCU_NOW_IS_OOB, MISC_RXDV_GATED_EN, MTPS_DEFAULT, OCP_FIFO_INIT_1,
    OCP_FIFO_INIT_1_VAL, OCP_FIFO_INIT_2, OCP_FIFO_INIT_2_VAL, OCP_FIFO_INIT_3,
    OCP_FIFO_INIT_3_VAL, OCP_L12_CTRL, OCP_L12_MASK, OCP_LL_SHARE_FIFO, OCP_LL_SHARE_FIFO_DIS,
    OCP_TX_DESC_FMT, OCP_TX_DESC_FMT_NEW, OCP_UPS_CTRL, OCP_UPS_EN, REG_382_8125, REG_382_8125_VAL,
    REG_CFG9346, REG_CHIP_CMD, REG_CONFIG1, REG_CONFIG2, REG_CONFIG5, REG_CPLUS_CMD, REG_IDR0,
    REG_IDR4, REG_IMR0_8125, REG_INT_CFG0_8125, REG_INT_MITI_END_8125, REG_INT_MITI_START_8125,
    REG_ISR0_8125, REG_MAR0, REG_MAR4, REG_MCU, REG_MISC, REG_MTPS, REG_OCPDR, REG_PHY_STATUS,
    REG_Q_NUM_CTRL_8125, REG_RDSAR_HI, REG_RDSAR_LO, REG_RSS_CTRL_8125, REG_RX_CONFIG,
    REG_RX_MAX_SIZE, REG_THPDS_HI, REG_THPDS_LO, REG_TNPDS_HI, REG_TNPDS_LO, REG_TPPOLL_8125,
    REG_TX_CONFIG, RxStatus, TPPOLL_NPQ_8125, TXCFG_EMPTY, TXCFG_HWREV_MASK, decode_mac,
    decode_phy_status, decode_rx_opts1, find_ready_rx_slot, is_r8125_id, mac_is_valid,
    ocp_read_cmd, ocp_write_cmd, rx_arm_opts1, rx_config_base_val, rx_config_val,
    should_log_rx_err, should_log_tx_err, tx_config_val, tx_opts1, tx_pad_len,
};

use crate::smp::IrqSpinLock;

const PAGE: usize = 4096;
const BUF_PAGES: usize = (DESC_COUNT * BUF_SIZE) / PAGE; // 32 pages = 128 KiB
const RESET_TIMEOUT_MS: u64 = 100;
const FIFO_READY_TIMEOUT_MS: u64 = 5;
const TX_TIMEOUT_MS: u64 = 20;
const TX_REKICK_MS: u64 = 10;

struct R8125 {
    bar_va: usize,
    pci: HostNetPciDev,
    mac: [u8; 6],
    rx_ring: *mut Desc,
    rx_bufs: *mut u8,
    rx_bufs_pa: u64,
    rx_cur: usize,
    tx_ring: *mut Desc,
    tx_bufs: *mut u8,
    tx_bufs_pa: u64,
    tx_tail: usize,
}

// SAFETY: `R8125` owns its DMA pages for the life of the hypervisor and is only accessed while
// holding the `NIC` `IrqSpinLock`.
unsafe impl Send for R8125 {}

static NIC: IrqSpinLock<Option<R8125>> = IrqSpinLock::new(None);
static HW_RX_ERRORS: AtomicU64 = AtomicU64::new(0);
static LAST_RX_OK_OPTS1: AtomicU32 = AtomicU32::new(0);
static LAST_RX_ERR_OPTS1: AtomicU32 = AtomicU32::new(0);
static TX_ERR_LOG_COUNT: AtomicU64 = AtomicU64::new(0);

impl R8125 {
    #[inline]
    fn rd8(&self, off: usize) -> u8 {
        // SAFETY: `bar_va` is the uncached HHDM mapping of BAR2 (64 KiB) and `off < 0x10000`.
        unsafe { read_volatile((self.bar_va + off) as *const u8) }
    }

    #[inline]
    fn wr8(&self, off: usize, val: u8) {
        // SAFETY: `bar_va` is the uncached HHDM mapping of BAR2 (64 KiB) and `off < 0x10000`.
        unsafe { write_volatile((self.bar_va + off) as *mut u8, val) }
    }

    #[inline]
    fn rd16(&self, off: usize) -> u16 {
        // SAFETY: `bar_va` is the uncached HHDM mapping of BAR2 (64 KiB) and `off` is 2-aligned.
        unsafe { read_volatile((self.bar_va + off) as *const u16) }
    }

    #[inline]
    fn wr16(&self, off: usize, val: u16) {
        // SAFETY: `bar_va` is the uncached HHDM mapping of BAR2 (64 KiB) and `off` is 2-aligned.
        unsafe { write_volatile((self.bar_va + off) as *mut u16, val) }
    }

    #[inline]
    fn rd32(&self, off: usize) -> u32 {
        // SAFETY: `bar_va` is the uncached HHDM mapping of BAR2 (64 KiB) and `off` is 4-aligned.
        unsafe { read_volatile((self.bar_va + off) as *const u32) }
    }

    #[inline]
    fn wr32(&self, off: usize, val: u32) {
        // SAFETY: `bar_va` is the uncached HHDM mapping of BAR2 (64 KiB) and `off` is 4-aligned.
        unsafe { write_volatile((self.bar_va + off) as *mut u32, val) }
    }

    #[inline]
    fn ocp_read(&self, reg: u16) -> u16 {
        let Some(cmd) = ocp_read_cmd(reg) else {
            return 0;
        };
        self.wr32(REG_OCPDR, cmd);
        self.rd32(REG_OCPDR) as u16
    }

    #[inline]
    fn ocp_write(&self, reg: u16, val: u16) {
        if let Some(cmd) = ocp_write_cmd(reg, val) {
            self.wr32(REG_OCPDR, cmd);
        }
    }

    #[inline]
    fn ocp_modify(&self, reg: u16, mask: u16, set: u16) {
        let cur = self.ocp_read(reg);
        self.ocp_write(reg, (cur & !mask) | set);
    }

    fn log_tx_err(&self, reason: &str, idx: usize, len: usize, opts1: u32) {
        let count = TX_ERR_LOG_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        if !should_log_tx_err(count) {
            return;
        }
        let cmd = self.rd8(REG_CHIP_CMD);
        let tppoll = self.rd16(REG_TPPOLL_8125);
        let isr0 = self.rd32(REG_ISR0_8125);
        let txcfg = self.rd32(REG_TX_CONFIG);
        let pci_cmd =
            crate::pci::host_cfg_read(self.pci.bus, self.pci.dev, self.pci.func, 0x04) as u16;
        arch_x86_64::serial_println!(
            "[r8125] tx err={} #{} idx={} len={} cmd={:#04x} tppoll={:#06x} isr0={:#010x} txcfg={:#010x} opts1={:#010x} pci_cmd={:#06x}",
            reason,
            count,
            idx,
            len,
            cmd,
            tppoll,
            isr0,
            txcfg,
            opts1,
            pci_cmd
        );
        crate::fb::early_log_warn(format_args!(
            "[r8125] tx err={} #{} idx={} cmd={:#04x} tppoll={:#06x} isr0={:#x} opts1={:#x} pci={:#06x}",
            reason, count, idx, cmd, tppoll, isr0, opts1, pci_cmd
        ));
    }
}

/// Whether a bare-metal Realtek RTL8125 controller was found and initialized.
pub fn present() -> bool {
    NIC.lock().is_some()
}

/// Hardware MAC address read from `IDR0`/`IDR4`.
pub fn mac_addr() -> Option<[u8; 6]> {
    NIC.lock().as_ref().map(|n| n.mac)
}

/// PCI location & VID:DID of the bound RTL8125 controller.
pub fn pci_dev() -> Option<HostNetPciDev> {
    NIC.lock().as_ref().map(|n| n.pci)
}

/// Live `(link_up, speed_mbps)` decoded from `PHYstatus` (`0x6C`).
pub fn link_status() -> (bool, u16) {
    NIC.lock()
        .as_ref()
        .map(|n| decode_phy_status(n.rd32(REG_PHY_STATUS)))
        .unwrap_or((false, 0))
}

/// Returns `true` when `PHYstatus.LinkStatus` is currently set on the controller.
pub fn link_up() -> bool {
    link_status().0
}

/// Count of malformed/error RX descriptors recycled by the driver.
pub fn hw_rx_errors() -> u64 {
    HW_RX_ERRORS.load(Ordering::Relaxed)
}

/// Snapshot live RX hardware registers and descriptor `opts1` state for `net-dhcp-test`.
pub fn rx_diag() -> HostNetRxDiag {
    let g = NIC.lock();
    let Some(n) = g.as_ref() else {
        return HostNetRxDiag::default();
    };
    let idx = n.rx_cur;
    // SAFETY: `idx < DESC_COUNT` and `rx_ring` is an owned DMA descriptor ring of `R8125`.
    let cur_opts1 = unsafe { read_volatile(&raw const (*n.rx_ring.add(idx)).opts1) };
    HostNetRxDiag {
        backend: HW_NIC_R8125,
        chip_cmd: n.rd8(REG_CHIP_CMD),
        rx_cur: idx as u16,
        rms: n.rd16(REG_RX_MAX_SIZE),
        cplus_cmd: n.rd16(REG_CPLUS_CMD),
        rcr: n.rd32(REG_RX_CONFIG),
        misc: n.rd32(REG_MISC),
        isr0: n.rd32(REG_ISR0_8125),
        cur_opts1,
        last_ok_opts1: LAST_RX_OK_OPTS1.load(Ordering::Relaxed),
        last_err_opts1: LAST_RX_ERR_OPTS1.load(Ordering::Relaxed),
        hw_rx_errors: HW_RX_ERRORS.load(Ordering::Relaxed),
    }
}

/// Transmit one Ethernet frame (`14..=NET_FRAME_MAX` bytes) and wait for `DESC_OWN` to clear.
pub fn send_frame(frame: &[u8]) -> Result<u64, Errno> {
    let mut g = NIC.lock();
    let n = g.as_mut().ok_or(Errno::NoSys)?;
    let Some(tx_len) = tx_pad_len(frame.len()) else {
        n.log_tx_err("invalid_len", n.tx_tail, frame.len(), 0);
        return Err(Errno::Inval);
    };
    // Fail fast if cable/link is down so callers never stall on TX polling.
    if !decode_phy_status(n.rd32(REG_PHY_STATUS)).0 {
        n.log_tx_err("link_down", n.tx_tail, tx_len, 0);
        return Err(Errno::Busy);
    }
    let idx = n.tx_tail;
    let mut final_opts1 = 0u32;
    // SAFETY: `idx < DESC_COUNT` and `tx_ring` / `tx_bufs` are owned DMA buffers of `R8125`.
    unsafe {
        let desc = n.tx_ring.add(idx);
        let cur_opts1 = read_volatile(&raw const (*desc).opts1);
        if (cur_opts1 & DESC_OWN) != 0 {
            n.log_tx_err("ring_full", idx, tx_len, cur_opts1);
            return Err(Errno::Busy);
        }
        let dst = n.tx_bufs.add(idx * BUF_SIZE);
        core::ptr::copy_nonoverlapping(frame.as_ptr(), dst, frame.len());
        if tx_len > frame.len() {
            core::ptr::write_bytes(dst.add(frame.len()), 0, tx_len - frame.len());
        }
        let buf_pa = n.tx_bufs_pa + (idx * BUF_SIZE) as u64;
        write_volatile(&raw mut (*desc).addr, buf_pa);
        write_volatile(&raw mut (*desc).opts2, 0);
        fence(Ordering::SeqCst);
        write_volatile(&raw mut (*desc).opts1, tx_opts1(idx, DESC_COUNT, tx_len));
        fence(Ordering::SeqCst);
        n.tx_tail = (idx + 1) % DESC_COUNT;

        // RTL8125 doorbell (`TxPoll_8125` / `RGE_TXSTART` @ 0x90) is a 16-bit write of `BIT(0)`.
        n.wr16(REG_TPPOLL_8125, TPPOLL_NPQ_8125);
        let _ = n.rd8(REG_CHIP_CMD);

        let rekick_dl = tsc_deadline_ms(TX_REKICK_MS);
        let mut rekicked = false;
        let dl = tsc_deadline_ms(TX_TIMEOUT_MS);
        while !tsc_expired(dl) {
            final_opts1 = read_volatile(&raw const (*desc).opts1);
            if (final_opts1 & DESC_OWN) == 0 {
                return Ok(0);
            }
            if !rekicked && tsc_expired(rekick_dl) {
                n.wr16(REG_TPPOLL_8125, TPPOLL_NPQ_8125);
                let _ = n.rd8(REG_CHIP_CMD);
                rekicked = true;
            }
            core::hint::spin_loop();
        }
    }
    n.log_tx_err("tx_timeout", idx, tx_len, final_opts1);
    Err(Errno::Busy)
}

/// Poll the RX descriptor ring and copy one received Ethernet frame (FCS stripped) into `buf`.
pub fn recv_frame(buf: &mut [u8]) -> Option<usize> {
    let mut g = NIC.lock();
    let n = g.as_mut()?;
    // Non-posted PCIe MMIO read flushes any upstream posted DMA descriptor/payload writes from
    // the RTL8125 endpoint across the AM5 chipset / root complex before inspecting WB RAM.
    let mut last_isr = n.rd32(REG_ISR0_8125);
    let mut rearmed = false;
    for _ in 0..DESC_COUNT {
        let mut idx = n.rx_cur;
        // SAFETY: `idx < DESC_COUNT` and `rx_ring` / `rx_bufs` are owned DMA buffers of `R8125`.
        unsafe {
            let mut opts1 = read_volatile(&raw const (*n.rx_ring.add(idx)).opts1);
            if (opts1 & DESC_OWN) != 0 {
                // Fast WB-RAM scan across all 64 descriptors (<40 ns) to self-heal immediately
                // if RTL8125B's 8-descriptor prefetch / RDU recovery skipped ahead of `rx_cur`.
                let mut ring_opts1 = [DESC_OWN; DESC_COUNT];
                for (slot, dst) in ring_opts1.iter_mut().enumerate() {
                    *dst = read_volatile(&raw const (*n.rx_ring.add(slot)).opts1);
                }
                if let Some(ready_idx) = find_ready_rx_slot(&ring_opts1, idx) {
                    last_isr = n.rd32(REG_ISR0_8125);
                    fence(Ordering::SeqCst);
                    let recheck_cur = read_volatile(&raw const (*n.rx_ring.add(idx)).opts1);
                    if (recheck_cur & DESC_OWN) == 0 {
                        opts1 = recheck_cur;
                    } else {
                        n.rx_cur = ready_idx;
                        idx = ready_idx;
                        opts1 = read_volatile(&raw const (*n.rx_ring.add(idx)).opts1);
                    }
                }
            }
            let desc = n.rx_ring.add(idx);
            match decode_rx_opts1(opts1, BUF_SIZE) {
                RxStatus::Pending => {
                    if rearmed {
                        last_isr = n.rd32(REG_ISR0_8125);
                    }
                    let ack = last_isr & ISR0_RX_ACK_MASK;
                    if ack != 0 {
                        n.wr32(REG_ISR0_8125, ack);
                    }
                    return None;
                }
                RxStatus::Error => {
                    let count = HW_RX_ERRORS.fetch_add(1, Ordering::Relaxed) + 1;
                    LAST_RX_ERR_OPTS1.store(opts1, Ordering::Relaxed);
                    if should_log_rx_err(count) {
                        let isr = n.rd32(REG_ISR0_8125);
                        let rcr = n.rd32(REG_RX_CONFIG);
                        arch_x86_64::serial_println!(
                            "[r8125] rx err #{} idx={} opts1={:#010x} isr0={:#010x} rcr={:#010x}",
                            count,
                            idx,
                            opts1,
                            isr,
                            rcr
                        );
                    }
                    rearm_rx_desc(desc, n.rx_bufs_pa, idx);
                    n.rx_cur = (idx + 1) % DESC_COUNT;
                    rearmed = true;
                }
                RxStatus::Frame(frame_len) => {
                    fence(Ordering::SeqCst);
                    LAST_RX_OK_OPTS1.store(opts1, Ordering::Relaxed);
                    let copy_len = frame_len.min(buf.len());
                    let src = n.rx_bufs.add(idx * BUF_SIZE);
                    core::ptr::copy_nonoverlapping(src, buf.as_mut_ptr(), copy_len);
                    rearm_rx_desc(desc, n.rx_bufs_pa, idx);
                    n.rx_cur = (idx + 1) % DESC_COUNT;
                    // Unconditionally acknowledge ROK|RER|RDU|FOVW after re-arming so an RX
                    // ring-full pause (`RDU`/`FOVW`) resumes immediately on the first freed slot.
                    let ack = n.rd32(REG_ISR0_8125) & ISR0_RX_ACK_MASK;
                    if ack != 0 {
                        n.wr32(REG_ISR0_8125, ack);
                    }
                    return Some(copy_len);
                }
            }
        }
    }
    let ack = n.rd32(REG_ISR0_8125) & ISR0_RX_ACK_MASK;
    if ack != 0 {
        n.wr32(REG_ISR0_8125, ack);
    }
    None
}

/// Discard any stale buffered RX frames, confirm `RxEnable` + unicast/broadcast MAC filter +
/// `MISC.!RXDV_GATED_EN` are active, clear `ISR0_8125` overflow latches, and leave `rx_cur`
/// synchronized with the controller's live RX descriptor index (`HOST_NET_RX_FLUSH = 5`).
pub fn flush_and_rearm_rx() -> u32 {
    let mut g = NIC.lock();
    let Some(n) = g.as_mut() else {
        return 0;
    };
    let live_mac = decode_mac(n.rd32(REG_IDR0), n.rd32(REG_IDR4));
    if live_mac != n.mac {
        n.wr8(REG_CFG9346, CFG9346_UNLOCK);
        let idr0 = u32::from_le_bytes([n.mac[0], n.mac[1], n.mac[2], n.mac[3]]);
        let idr4 = u32::from_le_bytes([n.mac[4], n.mac[5], 0, 0]);
        n.wr32(REG_IDR0, idr0);
        n.wr32(REG_IDR4, idr4);
        n.wr8(REG_CFG9346, CFG9346_LOCK);
        let _ = n.rd8(REG_CFG9346);
    }
    let cmd = n.rd8(REG_CHIP_CMD);
    if (cmd & (CMD_TX_ENB | CMD_RX_ENB)) != (CMD_TX_ENB | CMD_RX_ENB) {
        n.wr8(REG_CHIP_CMD, CMD_TX_ENB | CMD_RX_ENB);
        let _ = n.rd8(REG_CHIP_CMD);
    }
    let want_rcr = rx_config_val();
    if n.rd32(REG_RX_CONFIG) != want_rcr {
        n.wr32(REG_RX_CONFIG, want_rcr);
        let _ = n.rd32(REG_RX_CONFIG);
    }
    let misc = n.rd32(REG_MISC);
    if (misc & MISC_RXDV_GATED_EN) != 0 {
        n.wr32(REG_MISC, misc & !MISC_RXDV_GATED_EN);
        let _ = n.rd32(REG_MISC);
    }

    let _ = n.rd32(REG_ISR0_8125);
    fence(Ordering::SeqCst);
    let mut drained = 0u32;
    for _ in 0..DESC_COUNT {
        // SAFETY: `rx_ring` holds `DESC_COUNT` owned DMA descriptors.
        unsafe {
            let mut ring_opts1 = [DESC_OWN; DESC_COUNT];
            for (slot, dst) in ring_opts1.iter_mut().enumerate() {
                *dst = read_volatile(&raw const (*n.rx_ring.add(slot)).opts1);
            }
            let Some(ready_idx) = find_ready_rx_slot(&ring_opts1, n.rx_cur) else {
                break;
            };
            rearm_rx_desc(n.rx_ring.add(ready_idx), n.rx_bufs_pa, ready_idx);
            n.rx_cur = (ready_idx + 1) % DESC_COUNT;
            drained += 1;
        }
    }
    let ack = n.rd32(REG_ISR0_8125) & ISR0_RX_ACK_MASK;
    if ack != 0 {
        n.wr32(REG_ISR0_8125, ack);
        let _ = n.rd32(REG_ISR0_8125);
    }
    drained
}

/// Re-arm RX descriptor `idx` for hardware ownership (`addr` + `opts2` written before `DESC_OWN`).
///
/// # Safety
/// `desc` must point to descriptor `idx` (`idx < DESC_COUNT`) inside `rx_ring`.
unsafe fn rearm_rx_desc(desc: *mut Desc, rx_bufs_pa: u64, idx: usize) {
    let buf_pa = rx_bufs_pa + (idx * BUF_SIZE) as u64;
    // SAFETY: caller guarantees `desc` is a valid descriptor slot in owned DMA memory.
    unsafe {
        write_volatile(&raw mut (*desc).addr, buf_pa);
        write_volatile(&raw mut (*desc).opts2, 0);
        fence(Ordering::SeqCst);
        write_volatile(
            &raw mut (*desc).opts1,
            rx_arm_opts1(idx, DESC_COUNT, BUF_SIZE),
        );
        fence(Ordering::SeqCst);
    }
}

/// Initialize a discovered Realtek RTL8125 (`10ec:8125`) PCI Ethernet controller.
pub fn init_from_pci(hhdm: u64, dev: HostNetPciDev) -> bool {
    if !is_r8125_id(dev.vendor, dev.device) {
        return false;
    }
    if dev.bar == 0 || dev.bar_is_io != 0 {
        arch_x86_64::serial_println!(
            "[r8125] {:02x}:{:02x}.{} unusable BAR{}={:#x} io={}",
            dev.bus,
            dev.dev,
            dev.func,
            dev.bar_idx,
            dev.bar,
            dev.bar_is_io
        );
        return false;
    }

    // Enable Memory Space (bit 1), Bus Master (bit 2), and disable legacy INTx (bit 10).
    let cmd = crate::pci::host_cfg_read(dev.bus, dev.dev, dev.func, 0x04);
    crate::pci::host_cfg_write(
        dev.bus,
        dev.dev,
        dev.func,
        0x04,
        (cmd & 0xFFFF) | 0x0006 | (1 << 10),
    );
    let pci_cmd_rb = crate::pci::host_cfg_read(dev.bus, dev.dev, dev.func, 0x04) as u16;

    // Map the 64 KiB MMIO register window uncached via HHDM.
    if !crate::nvme::map_mmio_2m(hhdm, dev.bar)
        || !crate::nvme::map_mmio_2m(hhdm, dev.bar.saturating_add(0xFFFF))
    {
        arch_x86_64::serial_println!("[r8125] failed to map BAR{}={:#x}", dev.bar_idx, dev.bar);
        return false;
    }

    let bar_va = (hhdm + dev.bar) as usize;
    let rd8 = |off: usize| -> u8 {
        // SAFETY: `bar_va` is uncached HHDM BAR2 MMIO (64 KiB).
        unsafe { read_volatile((bar_va + off) as *const u8) }
    };
    let wr8 = |off: usize, v: u8| {
        // SAFETY: `bar_va` is uncached HHDM BAR2 MMIO (64 KiB).
        unsafe { write_volatile((bar_va + off) as *mut u8, v) }
    };
    let rd32 = |off: usize| -> u32 {
        // SAFETY: `bar_va` is uncached HHDM BAR2 MMIO (64 KiB), `off` 4-aligned.
        unsafe { read_volatile((bar_va + off) as *const u32) }
    };
    let wr32 = |off: usize, v: u32| {
        // SAFETY: `bar_va` is uncached HHDM BAR2 MMIO (64 KiB), `off` 4-aligned.
        unsafe { write_volatile((bar_va + off) as *mut u32, v) }
    };
    let ocp_read = |reg: u16| -> u16 {
        let Some(cmd) = ocp_read_cmd(reg) else {
            return 0;
        };
        wr32(REG_OCPDR, cmd);
        rd32(REG_OCPDR) as u16
    };
    let ocp_write = |reg: u16, val: u16| {
        if let Some(cmd) = ocp_write_cmd(reg, val) {
            wr32(REG_OCPDR, cmd);
        }
    };
    let wait_ll_fifo = || {
        let dl = tsc_deadline_ms(FIFO_READY_TIMEOUT_MS);
        while !tsc_expired(dl) {
            if (rd8(REG_MCU) & MCU_LINK_LIST_RDY) != 0 {
                break;
            }
            core::hint::spin_loop();
        }
    };

    // Mask and acknowledge all interrupts before touching TX/RX state (zero interrupt-storm risk).
    wr32(REG_IMR0_8125, 0);
    wr32(REG_ISR0_8125, 0xFFFF_FFFF);

    // Snapshot hardware MAC and silicon revision before reset.
    let pre_mac = decode_mac(rd32(REG_IDR0), rd32(REG_IDR4));
    let hwrev = rd32(REG_TX_CONFIG) & TXCFG_HWREV_MASK;

    // Pre-reset OOB exit & shared-FIFO bringup (matches Linux `rtl_hw_init_8125`):
    // gate RX, stop TX/RX, release BIOS/OOB ownership (`MCU.NOW_IS_OOB = 0`), and init share FIFO.
    wr32(REG_MISC, rd32(REG_MISC) | MISC_RXDV_GATED_EN);
    wr8(REG_CHIP_CMD, rd8(REG_CHIP_CMD) & !(CMD_TX_ENB | CMD_RX_ENB));
    let pause_dl = tsc_deadline_ms(1);
    while !tsc_expired(pause_dl) {
        core::hint::spin_loop();
    }
    let drain_dl = tsc_deadline_ms(2);
    while !tsc_expired(drain_dl) && (rd32(REG_TX_CONFIG) & TXCFG_EMPTY) == 0 {
        core::hint::spin_loop();
    }
    wr8(REG_MCU, rd8(REG_MCU) & !MCU_NOW_IS_OOB);
    let e8de = ocp_read(OCP_LL_SHARE_FIFO);
    ocp_write(OCP_LL_SHARE_FIFO, e8de & !OCP_LL_SHARE_FIFO_DIS);
    wait_ll_fifo();
    ocp_write(OCP_FIFO_INIT_1, OCP_FIFO_INIT_1_VAL);
    ocp_write(OCP_FIFO_INIT_2, OCP_FIFO_INIT_2_VAL);
    ocp_write(OCP_FIFO_INIT_3, OCP_FIFO_INIT_3_VAL);
    wait_ll_fifo();

    wr8(REG_CHIP_CMD, CMD_RESET);
    let rst_dl = tsc_deadline_ms(RESET_TIMEOUT_MS);
    let mut reset_ok = false;
    while !tsc_expired(rst_dl) {
        if (rd8(REG_CHIP_CMD) & CMD_RESET) == 0 {
            reset_ok = true;
            break;
        }
        core::hint::spin_loop();
    }
    if !reset_ok {
        arch_x86_64::serial_println!("[r8125] software reset timed out; skipping NIC");
        return false;
    }

    // Re-mask interrupts after reset.
    wr32(REG_IMR0_8125, 0);
    wr32(REG_ISR0_8125, 0xFFFF_FFFF);

    let post_mac = decode_mac(rd32(REG_IDR0), rd32(REG_IDR4));
    let (mac, restore_mac) = if mac_is_valid(&post_mac) {
        (post_mac, false)
    } else if mac_is_valid(&pre_mac) {
        (pre_mac, true)
    } else {
        arch_x86_64::serial_println!(
            "[r8125] invalid hardware MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}; skipping NIC",
            post_mac[0],
            post_mac[1],
            post_mac[2],
            post_mac[3],
            post_mac[4],
            post_mac[5]
        );
        return false;
    };

    // Allocate DMA rings & packet buffers once (free any partial allocations on OOM).
    let Some(rx_ring_pa) = alloc_zero_pages(hhdm, 1) else {
        return false;
    };
    let Some(rx_bufs_pa) = alloc_zero_pages(hhdm, BUF_PAGES) else {
        free_pages(rx_ring_pa, 1);
        return false;
    };
    let Some(tx_ring_pa) = alloc_zero_pages(hhdm, 1) else {
        free_pages(rx_bufs_pa, BUF_PAGES);
        free_pages(rx_ring_pa, 1);
        return false;
    };
    let Some(tx_bufs_pa) = alloc_zero_pages(hhdm, BUF_PAGES) else {
        free_pages(tx_ring_pa, 1);
        free_pages(rx_bufs_pa, BUF_PAGES);
        free_pages(rx_ring_pa, 1);
        return false;
    };

    let nic = R8125 {
        bar_va,
        pci: dev,
        mac,
        rx_ring: (hhdm + rx_ring_pa) as *mut Desc,
        rx_bufs: (hhdm + rx_bufs_pa) as *mut u8,
        rx_bufs_pa,
        rx_cur: 0,
        tx_ring: (hhdm + tx_ring_pa) as *mut Desc,
        tx_bufs: (hhdm + tx_bufs_pa) as *mut u8,
        tx_bufs_pa,
        tx_tail: 0,
    };

    // Initialize RX descriptors (owned by NIC, wrapped at EOR) and TX descriptors (owned by CPU).
    for i in 0..DESC_COUNT {
        // SAFETY: `rx_ring` and `tx_ring` each hold `DESC_COUNT` 16-byte descriptors in owned DMA.
        unsafe {
            write_volatile(
                nic.rx_ring.add(i),
                Desc {
                    opts1: rx_arm_opts1(i, DESC_COUNT, BUF_SIZE),
                    opts2: 0,
                    addr: rx_bufs_pa + (i * BUF_SIZE) as u64,
                },
            );
            write_volatile(
                nic.tx_ring.add(i),
                Desc {
                    opts1: if i + 1 == DESC_COUNT { DESC_EOR } else { 0 },
                    opts2: 0,
                    addr: tx_bufs_pa + (i * BUF_SIZE) as u64,
                },
            );
        }
    }
    fence(Ordering::SeqCst);

    // Unlock protected config registers, run RTL8125B startup sequence, program ring bases,
    // lock config registers, then enable TE/RE BEFORE writing RxConfig/TxConfig (Realtek order).
    nic.wr8(REG_CFG9346, CFG9346_UNLOCK);

    if restore_mac {
        let idr0 = u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]);
        let idr4 = u32::from_le_bytes([mac[4], mac[5], 0, 0]);
        nic.wr32(REG_IDR0, idr0);
        nic.wr32(REG_IDR4, idr4);
    }

    // Raw Ethernet frames in CPlusCmd; disable interrupt coalescing (matches `rtl_hw_start_8125`).
    nic.wr16(REG_CPLUS_CMD, 0);
    nic.wr8(REG_INT_CFG0_8125, 0);
    let mut miti = REG_INT_MITI_START_8125;
    while miti < REG_INT_MITI_END_8125 {
        nic.wr32(miti, 0);
        miti += 4;
    }

    // RTL8125 common startup (`rtl_hw_start_8125_common`): single RX/TX queue 0, disable RSS,
    // disable UPS / PM / ASPM / ClkReq, and force standard 16-byte TX descriptors (`0xEB58[0]=0`).
    nic.wr16(REG_382_8125, REG_382_8125_VAL);
    nic.wr32(REG_RSS_CTRL_8125, 0);
    nic.wr16(REG_Q_NUM_CTRL_8125, 0);
    nic.ocp_modify(OCP_UPS_CTRL, OCP_UPS_EN, 0);
    nic.wr8(REG_CONFIG1, nic.rd8(REG_CONFIG1) & !CFG1_PM_EN);
    nic.ocp_modify(OCP_L12_CTRL, OCP_L12_MASK, 0);
    nic.wr8(REG_CONFIG2, nic.rd8(REG_CONFIG2) & !CFG2_CLKREQ_EN);
    nic.wr8(REG_CONFIG5, nic.rd8(REG_CONFIG5) & !CFG5_ASPM_EN);
    nic.ocp_modify(OCP_TX_DESC_FMT, OCP_TX_DESC_FMT_NEW, 0);
    let ocp_eb58 = nic.ocp_read(OCP_TX_DESC_FMT);

    nic.wr16(REG_RX_MAX_SIZE, BUF_SIZE as u16);
    nic.wr8(REG_MTPS, MTPS_DEFAULT);

    // Program base RxConfig (DMA burst / fetch / pause-slot, EnableRxDescV3=0, accept bits=0)
    // and TxConfig while CFG9346 is unlocked and BEFORE enabling ChipCmd.TE/RE (Linux r8169 order).
    nic.wr32(REG_RX_CONFIG, rx_config_base_val());
    nic.wr32(REG_TX_CONFIG, tx_config_val());

    // Clear multicast hash filter to prevent home-LAN multicast floods on the polling ring.
    nic.wr32(REG_MAR0, 0);
    nic.wr32(REG_MAR4, 0);

    // Program 64-bit DMA ring base addresses HIGH before LOW (matches Linux `r8169`).
    nic.wr32(REG_TNPDS_HI, (tx_ring_pa >> 32) as u32);
    nic.wr32(REG_TNPDS_LO, tx_ring_pa as u32);
    nic.wr32(REG_THPDS_HI, 0);
    nic.wr32(REG_THPDS_LO, 0);
    nic.wr32(REG_RDSAR_HI, (rx_ring_pa >> 32) as u32);
    nic.wr32(REG_RDSAR_LO, rx_ring_pa as u32);

    nic.wr8(REG_CFG9346, CFG9346_LOCK);
    let _ = nic.rd8(REG_CFG9346); // PCI posted-write commit

    // Enable transmitter and receiver, then enable unicast/broadcast accept filter and ungate RX.
    nic.wr8(REG_CHIP_CMD, CMD_TX_ENB | CMD_RX_ENB);
    let _ = nic.rd8(REG_CHIP_CMD);
    nic.wr32(REG_RX_CONFIG, rx_config_val());
    let _ = nic.rd32(REG_RX_CONFIG);
    nic.wr32(REG_MISC, nic.rd32(REG_MISC) & !MISC_RXDV_GATED_EN);
    let misc_rb = nic.rd32(REG_MISC);

    nic.wr32(REG_IMR0_8125, 0);
    nic.wr32(REG_ISR0_8125, 0xFFFF_FFFF);
    let chip_cmd_rb = nic.rd8(REG_CHIP_CMD);
    let rcr_rb = nic.rd32(REG_RX_CONFIG);
    let rms_rb = nic.rd16(REG_RX_MAX_SIZE);
    let cplus_rb = nic.rd16(REG_CPLUS_CMD);

    let (lu, speed) = decode_phy_status(nic.rd32(REG_PHY_STATUS));
    arch_x86_64::serial_println!(
        "[r8125] {:02x}:{:02x}.{} id={:04x}:{:04x} rev={:#04x} hwrev={:#010x} bar{}={:#x} pci_cmd={:#06x} cmd={:#04x} rcr={:#010x} rms={:#06x} cplus={:#06x} misc={:#010x} eb58={:#06x} txr={:#x} rxr={:#x} mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} link={} speed={}M",
        dev.bus,
        dev.dev,
        dev.func,
        dev.vendor,
        dev.device,
        dev.rev,
        hwrev,
        dev.bar_idx,
        dev.bar,
        pci_cmd_rb,
        chip_cmd_rb,
        rcr_rb,
        rms_rb,
        cplus_rb,
        misc_rb,
        ocp_eb58,
        tx_ring_pa,
        rx_ring_pa,
        nic.mac[0],
        nic.mac[1],
        nic.mac[2],
        nic.mac[3],
        nic.mac[4],
        nic.mac[5],
        if lu { "up" } else { "down" },
        speed
    );
    crate::fb::early_log_args(format_args!(
        "[r8125] {:02x}:{:02x}.{} {:04x}:{:04x} pci={:#06x} cmd={:#04x} eb58={:#06x} link={} {}M",
        dev.bus,
        dev.dev,
        dev.func,
        dev.vendor,
        dev.device,
        pci_cmd_rb,
        chip_cmd_rb,
        ocp_eb58,
        if lu { "up" } else { "down" },
        speed
    ));
    *NIC.lock() = Some(nic);
    true
}

fn alloc_zero_pages(hhdm: u64, count: usize) -> Option<u64> {
    let pa = crate::memory::FRAMES
        .lock()
        .as_mut()?
        .alloc_contiguous(count as u64, 1)?;
    // SAFETY: `pa` is `count` freshly allocated contiguous 4 KiB physical frames in HHDM.
    unsafe { core::ptr::write_bytes((hhdm + pa) as *mut u8, 0, count * PAGE) };
    Some(pa)
}

fn free_pages(pa: u64, count: usize) {
    if let Some(f) = crate::memory::FRAMES.lock().as_mut() {
        let _ = f.free_contiguous(pa, count as u64);
    }
}

fn tsc_deadline_ms(ms: u64) -> u64 {
    let khz = u64::from(crate::cpuid::tsc_khz().max(1_000_000));
    arch_x86_64::cpu::rdtsc().wrapping_add(ms.saturating_mul(khz))
}

fn tsc_expired(deadline: u64) -> bool {
    (arch_x86_64::cpu::rdtsc().wrapping_sub(deadline) as i64) >= 0
}
