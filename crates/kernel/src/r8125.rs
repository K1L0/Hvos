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
use core::sync::atomic::{AtomicU64, Ordering, fence};

use hv_abi::{Errno, HostNetPciDev};
use virtio_modern::r8125::{
    BUF_SIZE, CFG9346_LOCK, CFG9346_UNLOCK, CMD_RESET, CMD_RX_ENB, CMD_TX_ENB, DESC_COUNT,
    DESC_EOR, DESC_OWN, Desc, MISC_RXDV_GATED_EN, MTPS_DEFAULT, REG_CFG9346, REG_CHIP_CMD,
    REG_CPLUS_CMD, REG_IDR0, REG_IDR4, REG_IMR0_8125, REG_ISR0_8125, REG_MAR0, REG_MAR4, REG_MISC,
    REG_MTPS, REG_PHY_STATUS, REG_RDSAR_HI, REG_RDSAR_LO, REG_RSS_CTRL_8125, REG_RX_CONFIG,
    REG_RX_MAX_SIZE, REG_THPDS_HI, REG_THPDS_LO, REG_TNPDS_HI, REG_TNPDS_LO, REG_TPPOLL_8125,
    REG_TX_CONFIG, RxStatus, TPPOLL_NPQ, TXCFG_EMPTY, TXCFG_HWREV_MASK, decode_mac,
    decode_phy_status, decode_rx_opts1, is_r8125_id, mac_is_valid, rx_arm_opts1, rx_config_val,
    tx_config_val, tx_opts1, tx_pad_len,
};

use crate::smp::IrqSpinLock;

const PAGE: usize = 4096;
const BUF_PAGES: usize = (DESC_COUNT * BUF_SIZE) / PAGE; // 16 pages = 64 KiB
const RESET_TIMEOUT_MS: u64 = 100;
const TX_TIMEOUT_MS: u64 = 20;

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

/// Transmit one Ethernet frame (`14..=NET_FRAME_MAX` bytes) and wait for `DESC_OWN` to clear.
pub fn send_frame(frame: &[u8]) -> Result<u64, Errno> {
    let Some(tx_len) = tx_pad_len(frame.len()) else {
        return Err(Errno::Inval);
    };
    let mut g = NIC.lock();
    let n = g.as_mut().ok_or(Errno::NoSys)?;
    // Fail fast if cable/link is down so callers never stall on TX polling.
    if !decode_phy_status(n.rd32(REG_PHY_STATUS)).0 {
        return Err(Errno::Busy);
    }
    let idx = n.tx_tail;
    // SAFETY: `idx < DESC_COUNT` and `tx_ring` / `tx_bufs` are owned DMA buffers of `R8125`.
    unsafe {
        let desc = n.tx_ring.add(idx);
        if (read_volatile(&raw const (*desc).opts1) & DESC_OWN) != 0 {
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
        n.wr8(REG_TPPOLL_8125, TPPOLL_NPQ);

        let dl = tsc_deadline_ms(TX_TIMEOUT_MS);
        while !tsc_expired(dl) {
            if (read_volatile(&raw const (*desc).opts1) & DESC_OWN) == 0 {
                return Ok(0);
            }
            core::hint::spin_loop();
        }
    }
    Err(Errno::Busy)
}

/// Poll the RX descriptor ring and copy one received Ethernet frame (FCS stripped) into `buf`.
pub fn recv_frame(buf: &mut [u8]) -> Option<usize> {
    let mut g = NIC.lock();
    let n = g.as_mut()?;
    for _ in 0..DESC_COUNT {
        let idx = n.rx_cur;
        // SAFETY: `idx < DESC_COUNT` and `rx_ring` / `rx_bufs` are owned DMA buffers of `R8125`.
        unsafe {
            let desc = n.rx_ring.add(idx);
            let opts1 = read_volatile(&raw const (*desc).opts1);
            match decode_rx_opts1(opts1, BUF_SIZE) {
                RxStatus::Pending => return None,
                RxStatus::Error => {
                    HW_RX_ERRORS.fetch_add(1, Ordering::Relaxed);
                    rearm_rx_desc(desc, n.rx_bufs_pa, idx);
                    n.rx_cur = (idx + 1) % DESC_COUNT;
                }
                RxStatus::Frame(frame_len) => {
                    fence(Ordering::SeqCst);
                    let copy_len = frame_len.min(buf.len());
                    let src = n.rx_bufs.add(idx * BUF_SIZE);
                    core::ptr::copy_nonoverlapping(src, buf.as_mut_ptr(), copy_len);
                    rearm_rx_desc(desc, n.rx_bufs_pa, idx);
                    n.rx_cur = (idx + 1) % DESC_COUNT;
                    return Some(copy_len);
                }
            }
        }
    }
    None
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

    // Mask and acknowledge all interrupts before touching TX/RX state (zero interrupt-storm risk).
    wr32(REG_IMR0_8125, 0);
    wr32(REG_ISR0_8125, 0xFFFF_FFFF);

    // Snapshot hardware MAC and silicon revision before reset.
    let pre_mac = decode_mac(rd32(REG_IDR0), rd32(REG_IDR4));
    let hwrev = rd32(REG_TX_CONFIG) & TXCFG_HWREV_MASK;

    // Gate RX, stop TX/RX engines, wait briefly for TX FIFO empty, then issue software reset.
    wr32(REG_MISC, rd32(REG_MISC) | MISC_RXDV_GATED_EN);
    wr8(REG_CHIP_CMD, 0);
    let drain_dl = tsc_deadline_ms(2);
    while !tsc_expired(drain_dl) && (rd32(REG_TX_CONFIG) & TXCFG_EMPTY) == 0 {
        core::hint::spin_loop();
    }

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

    // Unlock protected config registers, program rings & MAC parameters, then re-lock.
    nic.wr8(REG_CFG9346, CFG9346_UNLOCK);

    if restore_mac {
        let idr0 = u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]);
        let idr4 = u32::from_le_bytes([mac[4], mac[5], 0, 0]);
        nic.wr32(REG_IDR0, idr0);
        nic.wr32(REG_IDR4, idr4);
    }

    // Disable RSS (use single RX queue 0 on RDSAR) and keep raw Ethernet frames in CPlusCmd.
    nic.wr32(REG_RSS_CTRL_8125, 0);
    nic.wr16(REG_CPLUS_CMD, 0);
    nic.wr16(REG_RX_MAX_SIZE, BUF_SIZE as u16);
    nic.wr8(REG_MTPS, MTPS_DEFAULT);

    // Clear multicast hash filter to prevent home-LAN multicast floods on the polling ring.
    nic.wr32(REG_MAR0, 0);
    nic.wr32(REG_MAR4, 0);

    // Program 64-bit DMA ring base addresses (4 KiB page aligned >= 256-byte requirement).
    nic.wr32(REG_TNPDS_LO, tx_ring_pa as u32);
    nic.wr32(REG_TNPDS_HI, (tx_ring_pa >> 32) as u32);
    nic.wr32(REG_THPDS_LO, 0);
    nic.wr32(REG_THPDS_HI, 0);
    nic.wr32(REG_RDSAR_LO, rx_ring_pa as u32);
    nic.wr32(REG_RDSAR_HI, (rx_ring_pa >> 32) as u32);

    nic.wr32(REG_TX_CONFIG, tx_config_val());
    nic.wr32(REG_RX_CONFIG, rx_config_val());

    // Enable transmitter and receiver, then ungate RX data path (`RXDV_GATED_EN = 0`).
    nic.wr8(REG_CHIP_CMD, CMD_TX_ENB | CMD_RX_ENB);
    nic.wr32(REG_MISC, nic.rd32(REG_MISC) & !MISC_RXDV_GATED_EN);

    nic.wr8(REG_CFG9346, CFG9346_LOCK);
    nic.wr32(REG_IMR0_8125, 0);
    nic.wr32(REG_ISR0_8125, 0xFFFF_FFFF);

    let (lu, speed) = decode_phy_status(nic.rd32(REG_PHY_STATUS));
    arch_x86_64::serial_println!(
        "[r8125] {:02x}:{:02x}.{} id={:04x}:{:04x} rev={:#04x} hwrev={:#010x} bar{}={:#x} mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} link={} speed={}M",
        dev.bus,
        dev.dev,
        dev.func,
        dev.vendor,
        dev.device,
        dev.rev,
        hwrev,
        dev.bar_idx,
        dev.bar,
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
        "[r8125] {:02x}:{:02x}.{} {:04x}:{:04x} mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} link={} {}M",
        dev.bus,
        dev.dev,
        dev.func,
        dev.vendor,
        dev.device,
        nic.mac[0],
        nic.mac[1],
        nic.mac[2],
        nic.mac[3],
        nic.mac[4],
        nic.mac[5],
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
