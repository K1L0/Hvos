//! Bare-metal PCIe Intel `e1000e` (`82574L`, `8086:10D3` / `8086:100E`) Ethernet driver (card 29.1).
//!
//! Scans PCI configuration space (`0x0CF8`/`0x0CFC`) for `8086:10D3` (or `8086:100E`), enables
//! Bus Master + Memory Space, maps BAR0 MMIO registers uncached via HHDM, resets the controller,
//! reads the hardware MAC from `RAL0`/`RAH0`, brings the link up (`CTRL.SLU | CTRL.ASDE`), and
//! sets up 32-entry RX and TX DMA descriptor rings with 2048-byte packet buffers.
//!
//! All DMA pages are allocated once during [`init`] at boot and retained for the lifetime of the
//! hypervisor so runtime TX/RX never changes the free-frame count.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use hv_abi::Errno;

use crate::smp::IrqSpinLock;

const PCI_CONFIG_ADDR: u16 = 0x0CF8;
const PCI_CONFIG_DATA: u16 = 0x0CFC;

const INTEL_VENDOR: u16 = 0x8086;
const DEV_82574L: u16 = 0x10D3;
const DEV_82540EM: u16 = 0x100E;

// MMIO register offsets (BAR0).
const REG_CTRL: usize = 0x0000;
const REG_STATUS: usize = 0x0008;
const REG_ICR: usize = 0x00C0;
const REG_IMC: usize = 0x00D8;
const REG_RCTL: usize = 0x0100;
const REG_TCTL: usize = 0x0400;
const REG_TIPG: usize = 0x0410;
const REG_RDBAL: usize = 0x2800;
const REG_RDBAH: usize = 0x2804;
const REG_RDLEN: usize = 0x2808;
const REG_RDH: usize = 0x2810;
const REG_RDT: usize = 0x2818;
const REG_TDBAL: usize = 0x3800;
const REG_TDBAH: usize = 0x3804;
const REG_TDLEN: usize = 0x3808;
const REG_TDH: usize = 0x3810;
const REG_TDT: usize = 0x3818;
const REG_MTA_BASE: usize = 0x5200;
const REG_RAL0: usize = 0x5400;
const REG_RAH0: usize = 0x5404;

// CTRL bits.
const CTRL_LRST: u32 = 1 << 3;
const CTRL_ASDE: u32 = 1 << 5;
const CTRL_SLU: u32 = 1 << 6;
const CTRL_ILOS: u32 = 1 << 7;
const CTRL_RST: u32 = 1 << 26;
const CTRL_PHY_RST: u32 = 1 << 31;

// STATUS bits.
const STATUS_LU: u32 = 1 << 1;

// RCTL bits.
const RCTL_EN: u32 = 1 << 1;
const RCTL_SBP: u32 = 1 << 2;
const RCTL_UPE: u32 = 1 << 3;
const RCTL_MPE: u32 = 1 << 4;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;

// TCTL bits.
const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT_SHIFT: u32 = 4;
const TCTL_COLD_SHIFT: u32 = 12;

// Descriptor flags.
const RXD_STAT_DD: u8 = 1 << 0;
const TXD_CMD_EOP: u8 = 1 << 0;
const TXD_CMD_IFCS: u8 = 1 << 1;
const TXD_CMD_RS: u8 = 1 << 3;
const TXD_STAT_DD: u8 = 1 << 0;

const DESC_COUNT: usize = 32;
const BUF_SIZE: usize = 2048;
const PAGE: usize = 4096;
const BUF_PAGES: usize = (DESC_COUNT * BUF_SIZE) / PAGE; // 16 pages = 64 KiB
const SPIN_BUDGET: u32 = 5_000_000;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RxDesc {
    addr: u64,
    length: u16,
    checksum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TxDesc {
    addr: u64,
    length: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

const _: () = assert!(core::mem::size_of::<RxDesc>() == 16);
const _: () = assert!(core::mem::size_of::<TxDesc>() == 16);

struct E1000e {
    bar0_va: usize,
    bus: u8,
    dev: u8,
    func: u8,
    device: u16,
    rev: u8,
    mac: [u8; 6],
    rx_ring: *mut RxDesc,
    rx_bufs: *mut u8,
    rx_cur: usize,
    tx_ring: *mut TxDesc,
    tx_bufs: *mut u8,
    tx_tail: usize,
}

// SAFETY: `E1000e` owns its DMA pages for the life of the hypervisor and is only accessed
// while holding the `NIC` `IrqSpinLock`.
unsafe impl Send for E1000e {}

static NIC: IrqSpinLock<Option<E1000e>> = IrqSpinLock::new(None);

impl E1000e {
    #[inline]
    fn rd32(&self, off: usize) -> u32 {
        // SAFETY: `bar0_va` is the uncached HHDM mapping of BAR0 (128 KiB), `off` is 4-byte aligned.
        unsafe { read_volatile((self.bar0_va + off) as *const u32) }
    }

    #[inline]
    fn wr32(&self, off: usize, val: u32) {
        // SAFETY: `bar0_va` is the uncached HHDM mapping of BAR0 (128 KiB), `off` is 4-byte aligned.
        unsafe { write_volatile((self.bar0_va + off) as *mut u32, val) }
    }
}

/// Whether a bare-metal Intel `e1000e` controller was found and initialized.
pub fn present() -> bool {
    NIC.lock().is_some()
}

/// Hardware MAC address read from `RAL0`/`RAH0`.
pub fn mac_addr() -> Option<[u8; 6]> {
    NIC.lock().as_ref().map(|n| n.mac)
}

/// Returns true if `STATUS.LU` (link up) is set on the controller.
pub fn link_up() -> bool {
    NIC.lock()
        .as_ref()
        .is_some_and(|n| n.rd32(REG_STATUS) & STATUS_LU != 0)
}

/// PCI location & VID:DID of the bound `e1000e` controller `(bus, dev, func, vendor, device, rev)`.
pub fn pci_loc() -> Option<(u8, u8, u8, u16, u16, u8)> {
    NIC.lock()
        .as_ref()
        .map(|n| (n.bus, n.dev, n.func, INTEL_VENDOR, n.device, n.rev))
}

/// Transmit one Ethernet frame (`14..=NET_FRAME_MAX` bytes) and wait for TX descriptor DD.
pub fn send_frame(frame: &[u8]) -> Result<u64, Errno> {
    if frame.len() < 14 || frame.len() > hv_abi::NET_FRAME_MAX {
        return Err(Errno::Inval);
    }
    let mut g = NIC.lock();
    let n = g.as_mut().ok_or(Errno::NoSys)?;
    let idx = n.tx_tail;
    // SAFETY: `idx < DESC_COUNT` and `tx_ring` / `tx_bufs` are owned by `E1000e`.
    unsafe {
        let desc = n.tx_ring.add(idx);
        if read_volatile(&raw const (*desc).status) & TXD_STAT_DD == 0 {
            return Err(Errno::Busy);
        }
        let dst = n.tx_bufs.add(idx * BUF_SIZE);
        core::ptr::copy_nonoverlapping(frame.as_ptr(), dst, frame.len());
        write_volatile(&raw mut (*desc).length, frame.len() as u16);
        write_volatile(&raw mut (*desc).cso, 0);
        write_volatile(
            &raw mut (*desc).cmd,
            TXD_CMD_EOP | TXD_CMD_IFCS | TXD_CMD_RS,
        );
        write_volatile(&raw mut (*desc).status, 0);
        write_volatile(&raw mut (*desc).css, 0);
        write_volatile(&raw mut (*desc).special, 0);
        fence(Ordering::SeqCst);
        n.tx_tail = (idx + 1) % DESC_COUNT;
        n.wr32(REG_TDT, n.tx_tail as u32);
        for _ in 0..SPIN_BUDGET {
            if read_volatile(&raw const (*desc).status) & TXD_STAT_DD != 0 {
                return Ok(0);
            }
            core::hint::spin_loop();
        }
    }
    Err(Errno::Busy)
}

/// Poll the RX descriptor ring and copy one received Ethernet frame into `buf`.
pub fn recv_frame(buf: &mut [u8]) -> Option<usize> {
    let mut g = NIC.lock();
    let n = g.as_mut()?;
    let idx = n.rx_cur;
    // SAFETY: `idx < DESC_COUNT` and `rx_ring` / `rx_bufs` are owned by `E1000e`.
    unsafe {
        let desc = n.rx_ring.add(idx);
        let status = read_volatile(&raw const (*desc).status);
        if status & RXD_STAT_DD == 0 {
            return None;
        }
        fence(Ordering::SeqCst);
        let raw_len = usize::from(read_volatile(&raw const (*desc).length));
        let len = raw_len.min(buf.len()).min(BUF_SIZE);
        let src = n.rx_bufs.add(idx * BUF_SIZE);
        core::ptr::copy_nonoverlapping(src, buf.as_mut_ptr(), len);
        write_volatile(&raw mut (*desc).status, 0);
        fence(Ordering::SeqCst);
        n.wr32(REG_RDT, idx as u32);
        n.rx_cur = (idx + 1) % DESC_COUNT;
        if len >= 14 { Some(len) } else { None }
    }
}

/// Probe PCIe buses `0..8` for an Intel `e1000e` (`8086:10D3` / `8086:100E`) NIC and initialize it.
pub fn init(hhdm: u64) -> bool {
    let Some((bus, dev, func, dev_id)) = find_e1000e() else {
        return false;
    };

    // Enable Memory Space (bit 1) and Bus Master (bit 2).
    let cmd = pci_read(bus, dev, func, 0x04);
    pci_write(bus, dev, func, 0x04, cmd | 0x0006);

    let bar0_lo = pci_read(bus, dev, func, 0x10);
    if bar0_lo & 1 != 0 {
        arch_x86_64::serial_println!("[e1000e] unexpected I/O BAR0={:#x}", bar0_lo);
        return false;
    }
    let bar0_hi = if (bar0_lo >> 1) & 3 == 2 {
        u64::from(pci_read(bus, dev, func, 0x14))
    } else {
        0
    };
    let bar0_pa = (bar0_hi << 32) | u64::from(bar0_lo & !0xF);
    if bar0_pa == 0 {
        arch_x86_64::serial_println!("[e1000e] BAR0 unassigned");
        return false;
    }

    if !map_mmio_2m(hhdm, bar0_pa) || !map_mmio_2m(hhdm, bar0_pa + 0x1_FFFF) {
        arch_x86_64::serial_println!("[e1000e] failed to map BAR0={:#x}", bar0_pa);
        return false;
    }

    let Some(rx_ring_pa) = alloc_zero_pages(hhdm, 1) else {
        return false;
    };
    let Some(rx_bufs_pa) = alloc_zero_pages(hhdm, BUF_PAGES) else {
        return false;
    };
    let Some(tx_ring_pa) = alloc_zero_pages(hhdm, 1) else {
        return false;
    };
    let Some(tx_bufs_pa) = alloc_zero_pages(hhdm, BUF_PAGES) else {
        return false;
    };

    let rev = (pci_read(bus, dev, func, 0x08) & 0xFF) as u8;
    let mut nic = E1000e {
        bar0_va: (hhdm + bar0_pa) as usize,
        bus,
        dev,
        func,
        device: dev_id,
        rev,
        mac: [0; 6],
        rx_ring: (hhdm + rx_ring_pa) as *mut RxDesc,
        rx_bufs: (hhdm + rx_bufs_pa) as *mut u8,
        rx_cur: 0,
        tx_ring: (hhdm + tx_ring_pa) as *mut TxDesc,
        tx_bufs: (hhdm + tx_bufs_pa) as *mut u8,
        tx_tail: 0,
    };

    // Disable interrupts and reset controller.
    nic.wr32(REG_IMC, 0xFFFF_FFFF);
    let _ = nic.rd32(REG_ICR);
    let ctrl = nic.rd32(REG_CTRL);
    nic.wr32(REG_CTRL, ctrl | CTRL_RST);
    for _ in 0..SPIN_BUDGET {
        if nic.rd32(REG_CTRL) & CTRL_RST == 0 {
            break;
        }
        core::hint::spin_loop();
    }
    nic.wr32(REG_IMC, 0xFFFF_FFFF);
    let _ = nic.rd32(REG_ICR);

    // Read MAC from RAL0 / RAH0 and ensure Address Valid (bit 31) is set.
    let ral = nic.rd32(REG_RAL0);
    let rah = nic.rd32(REG_RAH0);
    nic.mac = [
        ral as u8,
        (ral >> 8) as u8,
        (ral >> 16) as u8,
        (ral >> 24) as u8,
        rah as u8,
        (rah >> 8) as u8,
    ];
    nic.wr32(REG_RAH0, rah | (1 << 31));

    // Clear multicast table array.
    for i in 0..128 {
        nic.wr32(REG_MTA_BASE + i * 4, 0);
    }

    // Bring link up (Set Link Up + Auto-Speed Detection Enable).
    let ctrl2 =
        (nic.rd32(REG_CTRL) | CTRL_SLU | CTRL_ASDE) & !CTRL_LRST & !CTRL_PHY_RST & !CTRL_ILOS;
    nic.wr32(REG_CTRL, ctrl2);

    // Populate RX descriptors and enable receiver.
    for i in 0..DESC_COUNT {
        // SAFETY: `rx_ring` holds `DESC_COUNT` 16-byte descriptors in owned DMA RAM.
        unsafe {
            write_volatile(
                nic.rx_ring.add(i),
                RxDesc {
                    addr: rx_bufs_pa + (i * BUF_SIZE) as u64,
                    ..Default::default()
                },
            );
        }
    }
    fence(Ordering::SeqCst);
    nic.wr32(REG_RDBAL, rx_ring_pa as u32);
    nic.wr32(REG_RDBAH, (rx_ring_pa >> 32) as u32);
    nic.wr32(REG_RDLEN, (DESC_COUNT * 16) as u32);
    nic.wr32(REG_RDH, 0);
    nic.wr32(REG_RDT, (DESC_COUNT - 1) as u32);
    nic.wr32(
        REG_RCTL,
        RCTL_EN | RCTL_SBP | RCTL_UPE | RCTL_MPE | RCTL_BAM | RCTL_SECRC,
    );

    // Populate TX descriptors (marked DD = available) and enable transmitter.
    for i in 0..DESC_COUNT {
        // SAFETY: `tx_ring` holds `DESC_COUNT` 16-byte descriptors in owned DMA RAM.
        unsafe {
            write_volatile(
                nic.tx_ring.add(i),
                TxDesc {
                    addr: tx_bufs_pa + (i * BUF_SIZE) as u64,
                    status: TXD_STAT_DD,
                    ..Default::default()
                },
            );
        }
    }
    fence(Ordering::SeqCst);
    nic.wr32(REG_TDBAL, tx_ring_pa as u32);
    nic.wr32(REG_TDBAH, (tx_ring_pa >> 32) as u32);
    nic.wr32(REG_TDLEN, (DESC_COUNT * 16) as u32);
    nic.wr32(REG_TDH, 0);
    nic.wr32(REG_TDT, 0);
    nic.wr32(REG_TIPG, 10 | (8 << 10) | (6 << 20));
    nic.wr32(
        REG_TCTL,
        TCTL_EN | TCTL_PSP | (0x0F << TCTL_CT_SHIFT) | (0x40 << TCTL_COLD_SHIFT),
    );

    let lu = nic.rd32(REG_STATUS) & STATUS_LU != 0;
    arch_x86_64::serial_println!(
        "[e1000e] {:02x}:{:02x}.{} id=8086:{:04x} bar0={:#x} mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} link={}",
        bus,
        dev,
        func,
        dev_id,
        bar0_pa,
        nic.mac[0],
        nic.mac[1],
        nic.mac[2],
        nic.mac[3],
        nic.mac[4],
        nic.mac[5],
        if lu { "up" } else { "down" }
    );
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

fn map_mmio_2m(hhdm: u64, phys: u64) -> bool {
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
            let Some(new_pa) = alloc_zero_pages(hhdm, 1) else {
                return false;
            };
            e = new_pa | P | RW;
            // SAFETY: installing a new present intermediate page-table frame.
            unsafe { write_volatile(entry_ptr, e) };
        } else if e & PS != 0 {
            return true;
        }
        table_pa = e & ADDR;
    }

    let pd_idx = (va >> 21) & 0x1FF;
    let pde_ptr = (hhdm + table_pa + pd_idx * 8) as *mut u64;
    let phys_2m = phys & !0x1F_FFFF;
    let pde = phys_2m | P | RW | PWT | PCD | PS | NX;
    // SAFETY: installing an uncached 2 MiB MMIO PDE for BAR0 and flushing TLB.
    unsafe {
        write_volatile(pde_ptr, pde);
        asm!("invlpg [{}]", in(reg) va, options(nostack, preserves_flags));
    }
    true
}

fn find_e1000e() -> Option<(u8, u8, u8, u16)> {
    for bus in 0..8u8 {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let id = pci_read(bus, dev, func, 0x00);
                if id == 0xFFFF_FFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                let vendor = (id & 0xFFFF) as u16;
                let device = (id >> 16) as u16;
                if vendor == INTEL_VENDOR && (device == DEV_82574L || device == DEV_82540EM) {
                    return Some((bus, dev, func, device));
                }
                if func == 0 && (pci_read(bus, dev, 0, 0x0C) & 0x0080_0000) == 0 {
                    break;
                }
            }
        }
    }
    None
}

fn pci_addr(bus: u8, dev: u8, func: u8, reg: u8) -> u32 {
    (1u32 << 31)
        | (u32::from(bus) << 16)
        | (u32::from(dev) << 11)
        | (u32::from(func) << 8)
        | u32::from(reg & 0xFC)
}

fn pci_read(bus: u8, dev: u8, func: u8, reg: u8) -> u32 {
    let addr = pci_addr(bus, dev, func, reg);
    let val: u32;
    // SAFETY: PCI config mechanism #1 ports 0x0CF8/0x0CFC at CPL 0.
    unsafe {
        asm!("out dx, eax", in("dx") PCI_CONFIG_ADDR, in("eax") addr, options(nomem, nostack));
        asm!("in eax, dx", out("eax") val, in("dx") PCI_CONFIG_DATA, options(nomem, nostack));
    }
    val
}

fn pci_write(bus: u8, dev: u8, func: u8, reg: u8, val: u32) {
    let addr = pci_addr(bus, dev, func, reg);
    // SAFETY: PCI config mechanism #1 ports 0x0CF8/0x0CFC at CPL 0.
    unsafe {
        asm!("out dx, eax", in("dx") PCI_CONFIG_ADDR, in("eax") addr, options(nomem, nostack));
        asm!("out dx, eax", in("dx") PCI_CONFIG_DATA, in("eax") val, options(nomem, nostack));
    }
}
