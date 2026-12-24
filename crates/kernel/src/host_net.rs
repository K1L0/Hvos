//! Host-facing legacy `virtio-net` PCI driver (card 21.0): the uplink NIC QEMU attaches with
//! `-netdev user,id=net0 -device virtio-net-pci,netdev=net0,disable-modern=on`.
//!
//! The hypervisor itself talks to the real (host-side) PCI bus 0 with config mechanism #1,
//! finds `1af4:1000`, negotiates only `VIRTIO_NET_F_MAC`, sets up RX queue 0 (pre-populated
//! with device-writable buffers) and TX queue 1 and polls both (no interrupts). Every frame the
//! device has pages for is allocated once in [`init`] and kept for the life of the hypervisor,
//! so using the NIC never changes the free-frame count. `dom0` reaches it through
//! `Hc::HostNetIo = 37` (`hypercall.rs`). Register map: docs/UPLINK.md, docs/VIRTIO.md.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, Ordering, fence};

use hv_abi::{Errno, HOST_NET_PCI_MAX, HostNetPciDev, HostNetRxDiag, HostNetStatus};
use spin::Mutex;
use virtio_modern::r8125::{is_ethernet_class, is_r8125_id, pci_rev_id, select_primary_bar};

const VIRTIO_VENDOR: u32 = 0x1AF4;
/// Legacy (transitional) `virtio-net` PCI device ID.
const VIRTIO_NET_DEVICE: u32 = 0x1000;
/// `VIRTIO_NET_F_MAC`: the device config space holds the MAC address.
const VIRTIO_NET_F_MAC: u32 = 1 << 5;

// Legacy I/O register offsets from BAR0.
const REG_DEVICE_FEATURES: u16 = 0x00;
const REG_GUEST_FEATURES: u16 = 0x04;
const REG_QUEUE_PFN: u16 = 0x08;
const REG_QUEUE_SIZE: u16 = 0x0C;
const REG_QUEUE_SELECT: u16 = 0x0E;
const REG_QUEUE_NOTIFY: u16 = 0x10;
const REG_STATUS: u16 = 0x12;
const REG_ISR: u16 = 0x13;
const REG_CONFIG_MAC: u16 = 0x14;

const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FAILED: u8 = 0x80;

const RXQ: u16 = 0;
const TXQ: u16 = 1;

const DESC_F_WRITE: u16 = 2;
/// `avail.flags` bit 0: the driver does not want interrupts.
const AVAIL_F_NO_INTERRUPT: u16 = 1;

/// Legacy `virtio_net_hdr` without `MRG_RXBUF`: flags, gso_type, hdr_len, gso_size, csum_start,
/// csum_offset.
const NET_HDR_LEN: usize = 10;
/// One packet buffer: header + largest frame, rounded to 2 KiB (two per frame).
const BUF_SIZE: usize = 2048;
/// RX buffers handed to the device (also the largest RX queue depth we use).
const RX_BUFS: usize = 16;
const PAGE: u64 = 4096;
/// Spin budget for the device to finish a transmit before `tx` reports `Busy`.
const TX_SPIN: u32 = 1_000_000;

/// One split virtqueue in physical memory reached through the HHDM.
struct Queue {
    size: u16,
    desc: *mut u8,
    avail: *mut u8,
    used: *mut u8,
    /// Free-running count of used entries already consumed.
    last_used: u16,
    /// Free-running avail index.
    avail_idx: u16,
}

impl Queue {
    fn desc_set(&self, i: u16, addr: u64, len: u32, flags: u16) {
        // SAFETY: `desc` points at a table of `size` 16-byte descriptors inside the frames
        // allocated for this queue, and `i < size` for every caller.
        unsafe {
            let d = self.desc.add(usize::from(i) * 16);
            write_volatile(d.cast::<u64>(), addr);
            write_volatile(d.add(8).cast::<u32>(), len);
            write_volatile(d.add(12).cast::<u16>(), flags);
            write_volatile(d.add(14).cast::<u16>(), 0);
        }
    }

    /// Make descriptor `head` available to the device.
    fn push_avail(&mut self, head: u16) {
        // SAFETY: the avail ring is `4 + 2 * size` bytes inside the queue frames; the slot
        // index is reduced modulo `size`.
        unsafe {
            let slot = usize::from(self.avail_idx % self.size);
            write_volatile(self.avail.add(4 + slot * 2).cast::<u16>(), head);
            fence(Ordering::SeqCst);
            self.avail_idx = self.avail_idx.wrapping_add(1);
            write_volatile(self.avail.add(2).cast::<u16>(), self.avail_idx);
        }
        fence(Ordering::SeqCst);
    }

    /// Pop one used element `(descriptor id, bytes written)` if the device completed any.
    fn pop_used(&mut self) -> Option<(u16, u32)> {
        // SAFETY: the used ring is `4 + 8 * size` bytes inside the queue frames; the slot
        // index is reduced modulo `size`.
        unsafe {
            let idx = read_volatile(self.used.add(2).cast::<u16>());
            if idx == self.last_used {
                return None;
            }
            fence(Ordering::SeqCst);
            let slot = usize::from(self.last_used % self.size);
            let e = self.used.add(4 + slot * 8);
            let id = read_volatile(e.cast::<u32>());
            let len = read_volatile(e.add(4).cast::<u32>());
            self.last_used = self.last_used.wrapping_add(1);
            Some((id as u16, len))
        }
    }
}

struct HostNet {
    io: u16,
    bus: u8,
    dev: u8,
    func: u8,
    rev: u8,
    mac: [u8; 6],
    rxq: Queue,
    txq: Queue,
    /// Virtual address of `RX_BUFS` contiguous `BUF_SIZE` receive buffers.
    rx_bufs: *mut u8,
    /// Physical address of `rx_bufs`.
    rx_bufs_pa: u64,
    /// Virtual / physical address of the single transmit buffer.
    tx_buf: *mut u8,
    tx_buf_pa: u64,
    /// A transmit was submitted and its completion has not been reaped yet.
    tx_inflight: bool,
}

// SAFETY: the raw pointers address frames owned by this driver for the life of the hypervisor
// and are only dereferenced while holding the `NIC` mutex.
unsafe impl Send for HostNet {}

static NIC: Mutex<Option<HostNet>> = Mutex::new(None);
static PCI_ETH_DEVS: crate::smp::IrqSpinLock<([HostNetPciDev; HOST_NET_PCI_MAX], usize)> =
    crate::smp::IrqSpinLock::new((
        [HostNetPciDev {
            bar: 0,
            vendor: 0,
            device: 0,
            bus: 0,
            dev: 0,
            func: 0,
            rev: 0,
            bar_idx: 0,
            bar_is_io: 0,
            _pad: [0; 6],
        }; HOST_NET_PCI_MAX],
        0,
    ));
static TX_PACKETS: AtomicU64 = AtomicU64::new(0);
static RX_PACKETS: AtomicU64 = AtomicU64::new(0);
static TX_ERRORS: AtomicU64 = AtomicU64::new(0);
static RX_ERRORS: AtomicU64 = AtomicU64::new(0);

/// Whether an uplink NIC was found and initialised.
pub fn present() -> bool {
    crate::e1000e::present() || crate::r8125::present() || NIC.lock().is_some()
}

/// The NIC's hardware MAC, read from the device config space at init.
pub fn mac() -> Option<[u8; 6]> {
    if let Some(m) = crate::e1000e::mac_addr() {
        return Some(m);
    }
    if let Some(m) = crate::r8125::mac_addr() {
        return Some(m);
    }
    NIC.lock().as_ref().map(|n| n.mac)
}

/// Live host NIC status, packet counters, and discovered class `0x020000` PCI Ethernet devices.
pub fn status() -> HostNetStatus {
    let (pci_devs, pci_count) = *PCI_ETH_DEVS.lock();
    let tx_packets = TX_PACKETS.load(Ordering::Relaxed);
    let rx_packets = RX_PACKETS.load(Ordering::Relaxed);
    let tx_errors = TX_ERRORS.load(Ordering::Relaxed);
    let rx_errors = RX_ERRORS.load(Ordering::Relaxed) + crate::r8125::hw_rx_errors();

    if let Some((bus, dev, func, vendor, device, rev)) = crate::e1000e::pci_loc() {
        let link_up = crate::e1000e::link_up();
        return HostNetStatus {
            backend: hv_abi::HW_NIC_E1000E,
            present: 1,
            link_up: u8::from(link_up),
            pci_count: pci_count as u8,
            vendor,
            device,
            bus,
            dev,
            func,
            rev,
            mac: crate::e1000e::mac_addr().unwrap_or([0; 6]),
            speed_mbps: if link_up { 1000 } else { 0 },
            _pad: 0,
            tx_packets,
            rx_packets,
            tx_errors,
            rx_errors,
            pci_devs,
        };
    }

    if let Some(p) = crate::r8125::pci_dev() {
        let (link_up, speed_mbps) = crate::r8125::link_status();
        return HostNetStatus {
            backend: hv_abi::HW_NIC_R8125,
            present: 1,
            link_up: u8::from(link_up),
            pci_count: pci_count as u8,
            vendor: p.vendor,
            device: p.device,
            bus: p.bus,
            dev: p.dev,
            func: p.func,
            rev: p.rev,
            mac: crate::r8125::mac_addr().unwrap_or([0; 6]),
            speed_mbps,
            _pad: 0,
            tx_packets,
            rx_packets,
            tx_errors,
            rx_errors,
            pci_devs,
        };
    }

    if let Some(n) = NIC.lock().as_ref() {
        return HostNetStatus {
            backend: hv_abi::HW_NIC_VIRTIO,
            present: 1,
            link_up: 1,
            pci_count: pci_count as u8,
            vendor: VIRTIO_VENDOR as u16,
            device: VIRTIO_NET_DEVICE as u16,
            bus: n.bus,
            dev: n.dev,
            func: n.func,
            rev: n.rev,
            mac: n.mac,
            speed_mbps: 1000,
            _pad: 0,
            tx_packets,
            rx_packets,
            tx_errors,
            rx_errors,
            pci_devs,
        };
    }

    let first_pci = if pci_count > 0 {
        pci_devs[0]
    } else {
        HostNetPciDev::default()
    };
    HostNetStatus {
        backend: if pci_count > 0 {
            hv_abi::HW_NIC_PCI_OTHER
        } else {
            hv_abi::HW_NIC_NONE
        },
        present: 0,
        link_up: 0,
        pci_count: pci_count as u8,
        vendor: first_pci.vendor,
        device: first_pci.device,
        bus: first_pci.bus,
        dev: first_pci.dev,
        func: first_pci.func,
        rev: first_pci.rev,
        mac: [0; 6],
        speed_mbps: 0,
        _pad: 0,
        tx_packets,
        rx_packets,
        tx_errors,
        rx_errors,
        pci_devs,
    }
}

/// Live hardware RX diagnostic snapshot (`HOST_NET_RX_DIAG = 4`).
pub fn rx_diag() -> HostNetRxDiag {
    if crate::r8125::present() {
        return crate::r8125::rx_diag();
    }
    let backend = if crate::e1000e::present() {
        hv_abi::HW_NIC_E1000E
    } else if NIC.lock().is_some() {
        hv_abi::HW_NIC_VIRTIO
    } else {
        hv_abi::HW_NIC_NONE
    };
    HostNetRxDiag {
        backend,
        hw_rx_errors: RX_ERRORS.load(Ordering::Relaxed),
        ..HostNetRxDiag::default()
    }
}

/// Transmit one Ethernet frame (`14..=NET_FRAME_MAX` bytes).
pub fn tx(frame: &[u8]) -> Result<u64, Errno> {
    let res = if crate::e1000e::present() {
        crate::e1000e::send_frame(frame)
    } else if crate::r8125::present() {
        crate::r8125::send_frame(frame)
    } else {
        tx_virtio(frame)
    };
    match res {
        Ok(v) => {
            TX_PACKETS.fetch_add(1, Ordering::Relaxed);
            Ok(v)
        }
        Err(e) => {
            TX_ERRORS.fetch_add(1, Ordering::Relaxed);
            Err(e)
        }
    }
}

fn tx_virtio(frame: &[u8]) -> Result<u64, Errno> {
    let mut g = NIC.lock();
    let n = g.as_mut().ok_or(Errno::NoSys)?;
    if !(14..=hv_abi::NET_FRAME_MAX).contains(&frame.len()) {
        return Err(Errno::Inval);
    }
    n.reap_tx(TX_SPIN);
    if n.tx_inflight {
        return Err(Errno::Busy);
    }
    // SAFETY: `tx_buf` is a `BUF_SIZE` buffer owned by the driver and `NET_HDR_LEN +
    // frame.len() <= BUF_SIZE`; the device is not using it (`tx_inflight` is false).
    unsafe {
        core::ptr::write_bytes(n.tx_buf, 0, NET_HDR_LEN);
        core::ptr::copy_nonoverlapping(frame.as_ptr(), n.tx_buf.add(NET_HDR_LEN), frame.len());
    }
    n.txq
        .desc_set(0, n.tx_buf_pa, (NET_HDR_LEN + frame.len()) as u32, 0);
    n.txq.push_avail(0);
    n.tx_inflight = true;
    outw(n.io + REG_QUEUE_NOTIFY, TXQ);
    // Wait for completion so the next call (or dom0 exit) never races the device on `tx_buf`.
    n.reap_tx(TX_SPIN);
    Ok(0)
}

/// Discard stale buffered RX frames and ensure the active NIC receiver stays armed
/// (`HOST_NET_RX_FLUSH = 5`).
pub fn flush_rx() -> u32 {
    if crate::r8125::present() {
        return crate::r8125::flush_and_rearm_rx();
    }
    let mut scratch = [0u8; hv_abi::NET_FRAME_MAX];
    let mut drained = 0u32;
    for _ in 0..128 {
        let got = if crate::e1000e::present() {
            crate::e1000e::recv_frame(&mut scratch).is_some()
        } else {
            rx_virtio(&mut scratch).is_ok()
        };
        if !got {
            break;
        }
        drained += 1;
    }
    drained
}

/// Pop the oldest received frame into `out`; `NoEnt` when none is pending.
pub fn rx(out: &mut [u8]) -> Result<usize, Errno> {
    let res = if crate::e1000e::present() {
        crate::e1000e::recv_frame(out).ok_or(Errno::NoEnt)
    } else if crate::r8125::present() {
        crate::r8125::recv_frame(out).ok_or(Errno::NoEnt)
    } else {
        rx_virtio(out)
    };
    match res {
        Ok(n) => {
            RX_PACKETS.fetch_add(1, Ordering::Relaxed);
            Ok(n)
        }
        Err(Errno::NoEnt) => Err(Errno::NoEnt),
        Err(e) => {
            RX_ERRORS.fetch_add(1, Ordering::Relaxed);
            Err(e)
        }
    }
}

fn rx_virtio(out: &mut [u8]) -> Result<usize, Errno> {
    let mut g = NIC.lock();
    let n = g.as_mut().ok_or(Errno::NoSys)?;
    let Some((id, len)) = n.rxq.pop_used() else {
        return Err(Errno::NoEnt);
    };
    let id = usize::from(id);
    let frame_len = (len as usize)
        .saturating_sub(NET_HDR_LEN)
        .min(BUF_SIZE - NET_HDR_LEN);
    let res = if id < RX_BUFS && frame_len <= out.len() {
        // SAFETY: buffer `id` lies inside the `RX_BUFS * BUF_SIZE` receive area and the device
        // reported `len` bytes written into it; `frame_len + NET_HDR_LEN <= BUF_SIZE`.
        unsafe {
            let src = n.rx_bufs.add(id * BUF_SIZE + NET_HDR_LEN);
            core::ptr::copy_nonoverlapping(src, out.as_mut_ptr(), frame_len);
        }
        Ok(frame_len)
    } else {
        Err(Errno::Inval)
    };
    // Give the buffer back to the device whatever happened.
    if id < RX_BUFS {
        n.rxq.push_avail(id as u16);
        outw(n.io + REG_QUEUE_NOTIFY, RXQ);
    }
    // Reading ISR acknowledges any legacy INTx the device raised (interrupts are never used).
    let _ = inb(n.io + REG_ISR);
    res
}

impl HostNet {
    fn reap_tx(&mut self, spins: u32) {
        let mut left = spins;
        while self.tx_inflight {
            if self.txq.pop_used().is_some() {
                self.tx_inflight = false;
                break;
            }
            if left == 0 {
                break;
            }
            left -= 1;
            core::hint::spin_loop();
        }
    }
}

/// Scan all host PCI/PCIe buses for class `0x020000` Ethernet controllers, log each one,
/// and initialise the first supported uplink NIC (`e1000e` -> `r8125` -> `virtio-net-pci`).
pub fn init(hhdm: u64) {
    let mut devs = [HostNetPciDev::default(); HOST_NET_PCI_MAX];
    let count = scan_pci_ethernet(&mut devs);
    *PCI_ETH_DEVS.lock() = (devs, count);
    if count == 0 {
        arch_x86_64::serial_println!("[net] pci: none");
    } else {
        for d in &devs[..count] {
            let kind = if d.bar_is_io != 0 { "io" } else { "mmio" };
            arch_x86_64::serial_println!(
                "[net] pci {:02x}:{:02x}.{} vid:did={:04x}:{:04x} rev={:#04x} bar={:#x} (bar{} {})",
                d.bus,
                d.dev,
                d.func,
                d.vendor,
                d.device,
                d.rev,
                d.bar,
                d.bar_idx,
                kind
            );
            crate::fb::early_log_args(format_args!(
                "[net] pci {:02x}:{:02x}.{} vid:did={:04x}:{:04x} rev={:#04x} bar={:#x}",
                d.bus, d.dev, d.func, d.vendor, d.device, d.rev, d.bar
            ));
        }
    }

    if crate::e1000e::init(hhdm) {
        if let Some(m) = crate::e1000e::mac_addr() {
            arch_x86_64::serial_println!(
                "[host-net] backend=e1000e mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                m[0],
                m[1],
                m[2],
                m[3],
                m[4],
                m[5]
            );
        }
        return;
    }

    for d in &devs[..count] {
        if is_r8125_id(d.vendor, d.device) && crate::r8125::init_from_pci(hhdm, *d) {
            if let Some(m) = crate::r8125::mac_addr() {
                let (lu, speed) = crate::r8125::link_status();
                arch_x86_64::serial_println!(
                    "[host-net] backend=r8125 mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} link={} speed={}M",
                    m[0],
                    m[1],
                    m[2],
                    m[3],
                    m[4],
                    m[5],
                    if lu { "up" } else { "down" },
                    speed
                );
            }
            return;
        }
    }

    match probe(hhdm) {
        Some(nic) => {
            let m = nic.mac;
            arch_x86_64::serial_println!(
                "[host-net] virtio-net io=0x{:x} mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} rxq={} txq={}",
                nic.io,
                m[0],
                m[1],
                m[2],
                m[3],
                m[4],
                m[5],
                nic.rxq.size,
                nic.txq.size
            );
            *NIC.lock() = Some(nic);
        }
        None => arch_x86_64::serial_println!("[host-net] no uplink virtio-net"),
    }
}

fn scan_pci_ethernet(out: &mut [HostNetPciDev; HOST_NET_PCI_MAX]) -> usize {
    let (mcfg_base, start_bus, end_bus) = crate::pci::host_ecam_range();
    let (min_bus, max_bus) = if mcfg_base != 0 {
        (start_bus, end_bus)
    } else {
        (0, 255)
    };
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
                if is_ethernet_class(class_reg) && n < out.len() {
                    let vendor = (id & 0xFFFF) as u16;
                    let device = (id >> 16) as u16;
                    let mut bars = [0u32; 6];
                    for (i, slot) in bars.iter_mut().enumerate() {
                        *slot = crate::pci::host_cfg_read(bus, dev, func, 0x10 + (i as u8) * 4);
                    }
                    let (bar, bar_idx, bar_is_io) = select_primary_bar(vendor, &bars);
                    out[n] = HostNetPciDev {
                        bar,
                        vendor,
                        device,
                        bus,
                        dev,
                        func,
                        rev: pci_rev_id(class_reg),
                        bar_idx,
                        bar_is_io: u8::from(bar_is_io),
                        _pad: [0; 6],
                    };
                    n += 1;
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

fn probe(hhdm: u64) -> Option<HostNet> {
    let dev = (0u32..32).find(|&d| {
        let id = pci_read(d, 0);
        id & 0xFFFF == VIRTIO_VENDOR && id >> 16 == VIRTIO_NET_DEVICE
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
    if features & VIRTIO_NET_F_MAC == 0 {
        outb(io + REG_STATUS, STATUS_FAILED);
        return None;
    }
    outl(io + REG_GUEST_FEATURES, VIRTIO_NET_F_MAC);

    let mut mac = [0u8; 6];
    for (i, b) in mac.iter_mut().enumerate() {
        *b = inb(io + REG_CONFIG_MAC + i as u16);
    }

    let setup = |q: u16| -> Option<Queue> {
        outw(io + REG_QUEUE_SELECT, q);
        let size = inw(io + REG_QUEUE_SIZE);
        if size == 0 || !size.is_power_of_two() {
            return None;
        }
        let n = u64::from(size);
        let avail_end = 16 * n + 6 + 2 * n;
        let used_off = avail_end.div_ceil(PAGE) * PAGE;
        let total = used_off + 6 + 8 * n;
        let frames = total.div_ceil(PAGE);
        let pa = alloc_dma(frames)?;
        let base = (hhdm + pa) as *mut u8;
        // SAFETY: `base..base + frames * PAGE` was just allocated and zeroed; every offset
        // below is inside it by construction of `used_off` / `total`.
        let queue = unsafe {
            Queue {
                size,
                desc: base,
                avail: base.add((16 * n) as usize),
                used: base.add(used_off as usize),
                last_used: 0,
                avail_idx: 0,
            }
        };
        // SAFETY: the avail ring header lies inside the queue frames.
        unsafe { write_volatile(queue.avail.cast::<u16>(), AVAIL_F_NO_INTERRUPT) };
        outl(io + REG_QUEUE_PFN, (pa / PAGE) as u32);
        Some(queue)
    };
    let mut rxq = setup(RXQ)?;
    let txq = setup(TXQ)?;

    let rx_frames = (RX_BUFS * BUF_SIZE) as u64 / PAGE;
    let rx_bufs_pa = alloc_dma(rx_frames)?;
    let tx_buf_pa = alloc_dma(1)?;
    let rx_bufs = (hhdm + rx_bufs_pa) as *mut u8;
    let tx_buf = (hhdm + tx_buf_pa) as *mut u8;
    for i in 0..RX_BUFS {
        rxq.desc_set(
            i as u16,
            rx_bufs_pa + (i * BUF_SIZE) as u64,
            BUF_SIZE as u32,
            DESC_F_WRITE,
        );
        rxq.push_avail(i as u16);
    }
    outb(
        io + REG_STATUS,
        STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_DRIVER_OK,
    );
    outw(io + REG_QUEUE_NOTIFY, RXQ);
    let rev = (pci_read(dev, 0x08) & 0xFF) as u8;
    Some(HostNet {
        io,
        bus: 0,
        dev: dev as u8,
        func: 0,
        rev,
        mac,
        rxq,
        txq,
        rx_bufs,
        rx_bufs_pa,
        tx_buf,
        tx_buf_pa,
        tx_inflight: false,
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
    // SAFETY: port I/O to the PCI configuration ports or to the BAR0 range of the virtio-net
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
