//! Minimal polling-mode xHCI (USB 3.x/2.0) + USB HID Boot-Protocol Keyboard driver.
//!
//! Designed for bare-metal UEFI hosts without legacy PS/2 i8042 or COM1 serial (e.g. AM5/Ryzen)
//! and verified under QEMU (`-device qemu-xhci -device usb-kbd`). Strictly polling-mode (no MSI /
//! MSI-X, no hubs/storage/mice): enumerates direct-attached root-hub Boot-Protocol keyboards,
//! feeds ASCII into `Hc::ConsoleRead` (`dom0>`) and PS/2 Set-1 scancodes into `FOCUS_POLL_HID`.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, Ordering, fence};

use crate::smp::IrqSpinLock;
use virtio_modern::hid_kbd::{
    BootKbdInterface, HidKbdState, encode_console_bytes, encode_set1, parse_boot_kbd_config,
    xhci_interrupt_interval,
};

const PCI_CONFIG_ADDR: u16 = 0x0CF8;
const PCI_CONFIG_DATA: u16 = 0x0CFC;

/// Number of TRBs per 4 KiB ring page (`4096 / 16 = 256`).
const RING_TRBS: usize = 256;
/// Last slot in a Command or Transfer ring holds the Link TRB back to index 0.
const RING_LINK_IDX: usize = RING_TRBS - 1;

/// TRB type codes (xHCI spec Table 6-91).
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_DISABLE_SLOT: u32 = 10;
const TRB_ADDRESS_DEV: u32 = 11;
const TRB_CONFIG_EP: u32 = 12;
const TRB_EVAL_CTX: u32 = 13;
const TRB_EVT_TRANSFER: u32 = 32;
const TRB_EVT_CMD_COMP: u32 = 33;

/// Completion codes (xHCI spec Table 6-90).
const CC_SUCCESS: u32 = 1;
const CC_SHORT_PKT: u32 = 13;

/// One 16-byte xHCI Transfer/Command/Event Request Block.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct Trb {
    param: u64,
    status: u32,
    control: u32,
}

/// Simple fixed-capacity byte FIFO (no heap allocation on hot poll path).
struct ByteQueue<const N: usize> {
    buf: [u8; N],
    head: usize,
    tail: usize,
    len: usize,
}

impl<const N: usize> ByteQueue<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    fn push(&mut self, b: u8) {
        if self.len < N {
            self.buf[self.tail] = b;
            self.tail = (self.tail + 1) % N;
            self.len += 1;
        }
    }

    fn pop(&mut self) -> Option<u8> {
        if self.len == 0 {
            return None;
        }
        let b = self.buf[self.head];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(b)
    }

    fn clear(&mut self) {
        self.head = 0;
        self.tail = 0;
        self.len = 0;
    }
}

/// Active consumer mode so keystrokes never duplicate across `ConsoleRead` and `FOCUS_POLL_HID`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConsumerMode {
    Ascii,
    Set1,
}

/// Active polling-mode xHCI controller + single direct-attached HID Boot Keyboard.
struct XhciKbd {
    hhdm: u64,
    op_base: u64,
    db_base: u64,
    rt_base: u64,
    ctx_size: usize,
    max_slots: usize,
    max_ports: usize,
    dcbaa_pa: u64,
    cmd_ring_pa: u64,
    cmd_enq: usize,
    cmd_pcs: bool,
    evt_ring_pa: u64,
    evt_deq: usize,
    evt_ccs: bool,
    // Active boot keyboard endpoint state
    slot_id: u8,
    dci: u8,
    int_ring_pa: u64,
    int_enq: usize,
    int_pcs: bool,
    report_pa: u64,
    // Keyboard translation state & output queues
    hid: HidKbdState,
    mode: ConsumerMode,
    ascii_q: ByteQueue<128>,
    set1_q: ByteQueue<128>,
}

/// Fast-path flag: false when no xHCI keyboard was enumerated at boot (1-instruction check).
static XHCI_KBD_READY: AtomicBool = AtomicBool::new(false);
static XHCI_STATE: IrqSpinLock<Option<XhciKbd>> = IrqSpinLock::new(None);

/// Probe PCI for xHCI controllers (`class=0x0C, subclass=0x03, prog_if=0x30`), initialize them,
/// and bind the first direct-attached USB HID Boot-Protocol Keyboard. Never panics; logs
/// `[xhci] no keyboard` and falls back to COM1 / PS/2 when absent.
pub fn init(hhdm: u64) {
    let mut found = [(0u8, 0u8, 0u8, 0u16, 0u16, 0u64); 4];
    let n_ctrl = scan_pci_xhci(&mut found);
    if n_ctrl == 0 {
        arch_x86_64::serial_println!("[xhci] no controller (no keyboard)");
        return;
    }

    for &(bus, dev, func, vid, pid, bar0_pa) in &found[..n_ctrl] {
        arch_x86_64::serial_println!(
            "[xhci] found {:02x}:{:02x}.{} {:04x}:{:04x} bar0={:#x}",
            bus,
            dev,
            func,
            vid,
            pid,
            bar0_pa
        );
        crate::fb::early_log_args(format_args!(
            "[xhci] found {:02x}:{:02x}.{} {:04x}:{:04x} bar0={:#x}",
            bus, dev, func, vid, pid, bar0_pa
        ));

        if let Some(kbd) = init_controller_for_kbd(hhdm, bus, dev, func, bar0_pa) {
            *XHCI_STATE.lock() = Some(kbd);
            XHCI_KBD_READY.store(true, Ordering::Release);
            return;
        }
    }

    arch_x86_64::serial_println!("[xhci] no keyboard");
    crate::fb::early_log_args(format_args!("[xhci] no keyboard"));
}

/// Clear queued keystrokes when focus switches between `dom0>` and a graphical guest.
pub fn clear_queues() {
    if !XHCI_KBD_READY.load(Ordering::Acquire) {
        return;
    }
    if let Some(ref mut x) = *XHCI_STATE.lock() {
        x.ascii_q.clear();
        x.set1_q.clear();
    }
}

/// Non-blocking poll for one ASCII/VT100 console byte (called by `Hc::ConsoleRead` when
/// `FOCUSED_DOM == FOCUS_NONE`, i.e. at `dom0>`).
pub fn try_read_ascii() -> Option<u8> {
    if !XHCI_KBD_READY.load(Ordering::Acquire) {
        return None;
    }
    let mut guard = XHCI_STATE.lock();
    let x = guard.as_mut()?;
    if x.mode != ConsumerMode::Ascii {
        x.mode = ConsumerMode::Ascii;
        x.ascii_q.clear();
    }
    x.poll_events();
    x.ascii_q.pop()
}

/// Non-blocking poll for one PS/2 Set-1 scancode byte (called by `FOCUS_POLL_HID` when a guest
/// tab is focused).
pub fn try_read_set1() -> Option<u64> {
    if !XHCI_KBD_READY.load(Ordering::Acquire) {
        return None;
    }
    let mut guard = XHCI_STATE.lock();
    let x = guard.as_mut()?;
    if x.mode != ConsumerMode::Set1 {
        x.mode = ConsumerMode::Set1;
        x.set1_q.clear();
    }
    x.poll_events();
    x.set1_q.pop().map(u64::from)
}

impl XhciKbd {
    fn read32(&self, addr: u64) -> u32 {
        // SAFETY: `addr` is within the uncached HHDM-mapped xHCI BAR0 MMIO window.
        unsafe { read_volatile(addr as *const u32) }
    }

    fn write32(&self, addr: u64, val: u32) {
        // SAFETY: `addr` is within the uncached HHDM-mapped xHCI BAR0 MMIO window.
        unsafe { write_volatile(addr as *mut u32, val) }
    }

    fn write64(&self, addr: u64, val: u64) {
        self.write32(addr, val as u32);
        self.write32(addr + 4, (val >> 32) as u32);
    }

    fn ring_doorbell(&self, slot: u8, target: u32) {
        fence(Ordering::SeqCst);
        self.write32(self.db_base + u64::from(slot) * 4, target);
    }

    fn push_cmd(&mut self, param: u64, status: u32, control_no_cycle: u32) {
        let trb = Trb {
            param,
            status,
            control: control_no_cycle | u32::from(self.cmd_pcs),
        };
        let dst = (self.hhdm + self.cmd_ring_pa) as *mut Trb;
        // SAFETY: `cmd_ring_pa` is a 4 KiB DMA frame holding `RING_TRBS` TRBs.
        unsafe {
            write_volatile(dst.add(self.cmd_enq), trb);
        }
        self.cmd_enq += 1;
        if self.cmd_enq == RING_LINK_IDX {
            let link = Trb {
                param: self.cmd_ring_pa,
                status: 0,
                control: (TRB_LINK << 10) | (1 << 1) /* Toggle Cycle */ | u32::from(self.cmd_pcs),
            };
            // SAFETY: index `RING_LINK_IDX` is the last TRB in the 4 KiB command ring page.
            unsafe {
                write_volatile(dst.add(RING_LINK_IDX), link);
            }
            self.cmd_enq = 0;
            self.cmd_pcs = !self.cmd_pcs;
        }
        self.ring_doorbell(0, 0);
    }

    fn pop_event(&mut self) -> Option<Trb> {
        let ptr = (self.hhdm + self.evt_ring_pa) as *const Trb;
        // SAFETY: `evt_ring_pa` is a 4 KiB DMA frame holding `RING_TRBS` Event TRBs.
        let trb = unsafe { read_volatile(ptr.add(self.evt_deq)) };
        if (trb.control & 1) != u32::from(self.evt_ccs) {
            return None;
        }
        fence(Ordering::Acquire);
        self.evt_deq += 1;
        if self.evt_deq == RING_TRBS {
            self.evt_deq = 0;
            self.evt_ccs = !self.evt_ccs;
        }
        let erdp = (self.evt_ring_pa + (self.evt_deq as u64) * 16) | (1 << 3); // EHB=1
        self.write64(self.rt_base + 0x20 + 0x18, erdp);
        Some(trb)
    }

    fn wait_event(&mut self, want_type: u32, timeout_ms: u64) -> Option<Trb> {
        let deadline = rdtsc().wrapping_add(ms_to_tsc(timeout_ms));
        while (rdtsc().wrapping_sub(deadline) as i64) < 0 {
            if let Some(ev) = self.pop_event() {
                let kind = (ev.control >> 10) & 0x3F;
                if kind == want_type {
                    return Some(ev);
                }
            }
            core::hint::spin_loop();
        }
        None
    }

    fn queue_int_in_trb(&mut self) {
        let trb = Trb {
            param: self.report_pa,
            status: 8,
            // TRB_NORMAL | IOC (bit 5) | ISP (bit 2) | cycle
            control: (TRB_NORMAL << 10) | (1 << 5) | (1 << 2) | u32::from(self.int_pcs),
        };
        let dst = (self.hhdm + self.int_ring_pa) as *mut Trb;
        // SAFETY: `int_ring_pa` is a 4 KiB DMA frame holding `RING_TRBS` Transfer TRBs.
        unsafe {
            write_volatile(dst.add(self.int_enq), trb);
        }
        self.int_enq += 1;
        if self.int_enq == RING_LINK_IDX {
            let link = Trb {
                param: self.int_ring_pa,
                status: 0,
                control: (TRB_LINK << 10) | (1 << 1) | u32::from(self.int_pcs),
            };
            // SAFETY: index `RING_LINK_IDX` is the last TRB in the 4 KiB transfer ring page.
            unsafe {
                write_volatile(dst.add(RING_LINK_IDX), link);
            }
            self.int_enq = 0;
            self.int_pcs = !self.int_pcs;
        }
        self.ring_doorbell(self.slot_id, u32::from(self.dci));
    }

    /// Non-blocking Event Ring poll: process any completed Transfer Events for our boot keyboard,
    /// diff the 8-byte HID report, and immediately re-queue the Interrupt IN Normal TRB.
    fn poll_events(&mut self) {
        for _ in 0..32 {
            let Some(ev) = self.pop_event() else {
                break;
            };
            let kind = (ev.control >> 10) & 0x3F;
            if kind != TRB_EVT_TRANSFER {
                continue;
            }
            let ev_slot = ((ev.control >> 24) & 0xFF) as u8;
            let ev_dci = ((ev.control >> 16) & 0x1F) as u8;
            if ev_slot != self.slot_id || ev_dci != self.dci {
                continue;
            }
            let cc = (ev.status >> 24) & 0xFF;
            if cc == CC_SUCCESS || cc == CC_SHORT_PKT {
                let mut report = [0u8; 8];
                let src = (self.hhdm + self.report_pa) as *const u8;
                // SAFETY: `report_pa` is a 4 KiB DMA page just written by the xHCI controller.
                unsafe {
                    for (i, b) in report.iter_mut().enumerate() {
                        *b = read_volatile(src.add(i));
                    }
                }
                let diff = self.hid.process_report(report);
                for &tr in diff.slice() {
                    match self.mode {
                        ConsumerMode::Ascii => {
                            let mut cbuf = [0u8; 4];
                            let n = encode_console_bytes(tr, &mut cbuf);
                            for &b in &cbuf[..n] {
                                self.ascii_q.push(b);
                            }
                        }
                        ConsumerMode::Set1 => {
                            let mut s1 = [0u8; 2];
                            let n = encode_set1(tr, &mut s1);
                            for &b in &s1[..n] {
                                self.set1_q.push(b);
                            }
                        }
                    }
                }
            }
            // Re-queue next Interrupt IN transfer immediately.
            self.queue_int_in_trb();
        }
    }
}

/// Initialize one PCI xHCI controller and enumerate its root-hub ports for a Boot Keyboard.
fn init_controller_for_kbd(hhdm: u64, bus: u8, dev: u8, func: u8, bar0_pa: u64) -> Option<XhciKbd> {
    if bar0_pa == 0 {
        return None;
    }
    // Enable Memory Space (bit 1) + Bus Master (bit 2), disable legacy INTx (bit 10).
    let cmd = pci_read(bus, dev, func, 0x04);
    pci_write(bus, dev, func, 0x04, (cmd | 0x6) | (1 << 10));

    if !crate::nvme::map_mmio_2m(hhdm, bar0_pa)
        || !crate::nvme::map_mmio_2m(hhdm, bar0_pa + 0x1_0000)
    {
        return None;
    }

    let base = hhdm + bar0_pa;
    // SAFETY: `base` points to the uncached HHDM-mapped xHCI capability registers.
    let cap0 = unsafe { read_volatile(base as *const u32) };
    if cap0 == 0xFFFF_FFFF || (cap0 & 0xFF) < 0x10 {
        return None;
    }
    let cap_len = u64::from(cap0 & 0xFF);
    // SAFETY: Capability registers at +0x04..+0x18 are standard xHCI BAR0 registers.
    let (hcsparams1, hcsparams2, hccparams1, dboff, rtsoff) = unsafe {
        (
            read_volatile((base + 0x04) as *const u32),
            read_volatile((base + 0x08) as *const u32),
            read_volatile((base + 0x10) as *const u32),
            u64::from(read_volatile((base + 0x14) as *const u32) & !0x3),
            u64::from(read_volatile((base + 0x18) as *const u32) & !0x1F),
        )
    };

    let max_slots = ((hcsparams1 & 0xFF) as usize).min(32);
    let max_ports = ((hcsparams1 >> 24) & 0xFF) as usize;
    let max_sp = ((((hcsparams2 >> 21) & 0x1F) << 5) | ((hcsparams2 >> 27) & 0x1F)) as usize;
    let ctx_size = if (hccparams1 & (1 << 2)) != 0 { 64 } else { 32 };
    let xecp = u64::from((hccparams1 >> 16) & 0xFFFF);

    if max_slots == 0 || max_ports == 0 {
        return None;
    }

    // 1. BIOS-to-OS handoff via USBLEGSUP extended capability (cap ID = 1) if present.
    bios_handoff(base, xecp);

    let op_base = base + cap_len;
    let db_base = base + dboff;
    let rt_base = base + rtsoff;

    // 2. Halt controller (clear USBCMD.RS) and wait for USBSTS.HCH == 1.
    // SAFETY: Operational registers USBCMD (+0x00) and USBSTS (+0x04) are valid MMIO.
    unsafe {
        let usbcmd = read_volatile(op_base as *const u32);
        write_volatile(op_base as *mut u32, usbcmd & !1);
    }
    if !wait_mmio_cond(op_base + 0x04, 1, 1, 250) {
        return None;
    }

    // 3. Reset controller (USBCMD.HCRST = 1) and wait for HCRST == 0 && USBSTS.CNR == 0.
    // SAFETY: Operational USBCMD (+0x00) HCRST reset bit.
    unsafe {
        write_volatile(op_base as *mut u32, 1 << 1);
    }
    if !wait_mmio_cond(op_base, 1 << 1, 0, 500) || !wait_mmio_cond(op_base + 0x04, 1 << 11, 0, 500)
    {
        return None;
    }

    // 4. Allocate DCBAA, optional Scratchpad Buffers, Command Ring, Event Ring, and ERST.
    let dcbaa_pa = alloc_zero_page(hhdm)?;
    let cmd_ring_pa = alloc_zero_page(hhdm)?;
    let evt_ring_pa = alloc_zero_page(hhdm)?;
    let erst_pa = alloc_zero_page(hhdm)?;

    if max_sp > 0 {
        let sp_count = max_sp.min(64);
        let sp_arr_pa = alloc_zero_page(hhdm)?;
        let sp_arr = (hhdm + sp_arr_pa) as *mut u64;
        for i in 0..sp_count {
            let page_pa = alloc_zero_page(hhdm)?;
            // SAFETY: `sp_arr_pa` is a 4 KiB DMA page holding up to 512 u64 scratchpad pointers.
            unsafe {
                write_volatile(sp_arr.add(i), page_pa);
            }
        }
        // SAFETY: `DCBAA[0]` points to the Scratchpad Buffer Array per xHCI §6.1.
        unsafe {
            write_volatile((hhdm + dcbaa_pa) as *mut u64, sp_arr_pa);
        }
    }

    let mut x = XhciKbd {
        hhdm,
        op_base,
        db_base,
        rt_base,
        ctx_size,
        max_slots,
        max_ports,
        dcbaa_pa,
        cmd_ring_pa,
        cmd_enq: 0,
        cmd_pcs: true,
        evt_ring_pa,
        evt_deq: 0,
        evt_ccs: true,
        slot_id: 0,
        dci: 0,
        int_ring_pa: 0,
        int_enq: 0,
        int_pcs: true,
        report_pa: 0,
        hid: HidKbdState::new(),
        mode: ConsumerMode::Ascii,
        ascii_q: ByteQueue::new(),
        set1_q: ByteQueue::new(),
    };

    // Program CONFIG (MaxSlotsEn), DCBAAP, CRCR (RCS = 1).
    x.write32(op_base + 0x38, x.max_slots as u32);
    x.write64(op_base + 0x30, dcbaa_pa);
    x.write64(op_base + 0x18, cmd_ring_pa | 1);

    // Program ERST entry 0 (single segment of 256 TRBs) and Interrupter 0 (polling: IE = 0).
    // SAFETY: `erst_pa` is a 4 KiB DMA frame formatted as an xHCI Event Ring Segment Table.
    unsafe {
        write_volatile((hhdm + erst_pa) as *mut u64, evt_ring_pa);
        write_volatile((hhdm + erst_pa + 8) as *mut u32, RING_TRBS as u32);
        write_volatile((hhdm + erst_pa + 12) as *mut u32, 0);
    }
    let ir0 = rt_base + 0x20;
    x.write32(ir0 + 0x00, 0); // IMAN: interrupts disabled (polling mode)
    x.write32(ir0 + 0x08, 1); // ERSTSZ = 1
    x.write64(ir0 + 0x18, evt_ring_pa); // ERDP
    x.write64(ir0 + 0x10, erst_pa); // ERSTBA (enables event ring)

    // Start controller (USBCMD.RS = 1, INTE = 0) and wait for USBSTS.HCH == 0.
    x.write32(op_base, 1);
    if !wait_mmio_cond(op_base + 0x04, 1, 0, 250) {
        return None;
    }

    // Brief settle for root-hub port connection detection on real hardware.
    delay_ms(20);

    // 5. Enumerate root-hub ports for a direct-attached HID Boot Keyboard.
    let dev_ctx_pa = alloc_zero_page(hhdm)?;
    let in_ctx_pa = alloc_zero_page(hhdm)?;
    let ep0_ring_pa = alloc_zero_page(hhdm)?;
    let data_pa = alloc_zero_page(hhdm)?;

    for port in 0..x.max_ports {
        let portsc_addr = op_base + 0x400 + (port as u64) * 0x10;
        let portsc = x.read32(portsc_addr);
        if (portsc & 1) == 0 {
            continue; // CCS == 0: nothing attached
        }
        let pre_speed = ((portsc >> 10) & 0xF) as u8;
        // Reset port (always for USB2, or whenever PED == 0) preserving PP (bit 9) and avoiding RW1C PED (bit 1).
        if pre_speed != 4 || (portsc & (1 << 1)) == 0 {
            let preserve = portsc & 0x0E00_0200;
            x.write32(portsc_addr, preserve | (1 << 9) | (1 << 4)); // PP | PR
            let deadline = rdtsc().wrapping_add(ms_to_tsc(150));
            while (rdtsc().wrapping_sub(deadline) as i64) < 0 {
                let st = x.read32(portsc_addr);
                if (st & (1 << 4)) == 0 && (st & (1 << 1)) != 0 {
                    // Clear Port Reset Change (PRC, bit 21) RW1C.
                    x.write32(portsc_addr, (st & 0x0E00_0200) | (1 << 21));
                    break;
                }
                core::hint::spin_loop();
            }
            delay_ms(10); // USB 2.0 TRSTRCY reset recovery
        }

        let portsc = x.read32(portsc_addr);
        if (portsc & (1 << 1)) == 0 {
            continue; // PED == 0: skip disabled port
        }
        let speed = ((portsc >> 10) & 0xF) as u8;
        if let Some(kbd_if) = probe_port_for_kbd(
            &mut x,
            port as u8,
            speed,
            dev_ctx_pa,
            in_ctx_pa,
            ep0_ring_pa,
            data_pa,
        ) {
            if configure_kbd_endpoint(&mut x, speed, kbd_if, dev_ctx_pa, in_ctx_pa) {
                arch_x86_64::serial_println!(
                    "[xhci] kbd slot={} port={} ep={:#x} mps={} speed={}",
                    x.slot_id,
                    port + 1,
                    kbd_if.ep_addr,
                    kbd_if.max_packet_size,
                    speed
                );
                crate::fb::early_log_args(format_args!(
                    "[xhci] kbd slot={} port={} ep={:#x} speed={}",
                    x.slot_id,
                    port + 1,
                    kbd_if.ep_addr,
                    speed
                ));
                return Some(x);
            }
        }
    }

    // No keyboard on this controller: halt controller cleanly before trying the next one.
    x.write32(op_base, 0);
    None
}

/// Enable a slot, address the device on `port` (0-based), read Device + Configuration descriptors,
/// and return the parsed Boot Keyboard interface if this device is a HID Boot Keyboard.
#[allow(clippy::too_many_arguments)]
fn probe_port_for_kbd(
    x: &mut XhciKbd,
    port: u8,
    speed: u8,
    dev_ctx_pa: u64,
    in_ctx_pa: u64,
    ep0_ring_pa: u64,
    data_pa: u64,
) -> Option<BootKbdInterface> {
    // 1. Enable Slot command.
    x.push_cmd(0, 0, TRB_ENABLE_SLOT << 10);
    let ev = x.wait_event(TRB_EVT_CMD_COMP, 250)?;
    if ((ev.status >> 24) & 0xFF) != CC_SUCCESS {
        return None;
    }
    let slot_id = ((ev.control >> 24) & 0xFF) as u8;
    if slot_id == 0 || usize::from(slot_id) > x.max_slots {
        return None;
    }

    // Zero contexts and EP0 ring for this slot attempt.
    zero_page(x.hhdm, dev_ctx_pa);
    zero_page(x.hhdm, in_ctx_pa);
    zero_page(x.hhdm, ep0_ring_pa);
    zero_page(x.hhdm, data_pa);

    // Install Output Device Context in DCBAA[slot_id].
    // SAFETY: `slot_id <= max_slots <= 32` fits well inside the 4 KiB DCBAA frame.
    unsafe {
        write_volatile(
            ((x.hhdm + x.dcbaa_pa) as *mut u64).add(usize::from(slot_id)),
            dev_ctx_pa,
        );
    }

    let mut ep0_mps: u16 = match speed {
        1 | 2 => 8, // Full/Low speed initial MPS (updated via Evaluate Context if FS bMaxPacketSize0 != 8)
        3 => 64,    // High speed
        4 => 512,   // Super speed
        _ => 8,
    };

    // Fill Input Context for Address Device: Add Flags = Slot (bit 0) | EP0 (bit 1).
    write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 0, 1, (1 << 0) | (1 << 1));
    // Slot Context (idx 1): Context Entries = 1, Speed, Root Hub Port Number (1-based).
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        1,
        0,
        (1 << 27) | (u32::from(speed) << 20),
    );
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        1,
        1,
        u32::from(port + 1) << 16,
    );
    // EP0 Context (idx 2): CErr=3, EP Type=4 (Control), Max Packet Size, Dequeue Ptr | DCS=1.
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        2,
        1,
        (3 << 1) | (4 << 3) | (u32::from(ep0_mps) << 16),
    );
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        2,
        2,
        (ep0_ring_pa as u32) | 1,
    );
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        2,
        3,
        (ep0_ring_pa >> 32) as u32,
    );
    write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 2, 4, 8);

    // 2. Address Device command (BSR = 0).
    x.push_cmd(
        in_ctx_pa,
        0,
        (u32::from(slot_id) << 24) | (TRB_ADDRESS_DEV << 10),
    );
    let ev = x.wait_event(TRB_EVT_CMD_COMP, 250);
    if ev.is_none() || ((ev.unwrap().status >> 24) & 0xFF) != CC_SUCCESS {
        disable_slot(x, slot_id);
        return None;
    }

    let mut ep0_enq = 0usize;
    let mut ep0_pcs = true;

    // 3. GET_DESCRIPTOR(Device, 8 bytes) to read bMaxPacketSize0.
    if !ep0_ctrl_xfer(
        x,
        slot_id,
        ep0_ring_pa,
        &mut ep0_enq,
        &mut ep0_pcs,
        0x80,
        6,
        0x0100,
        0,
        8,
        Some(data_pa),
    ) {
        disable_slot(x, slot_id);
        return None;
    }

    // SAFETY: `data_pa` holds the first 8 bytes of the USB Device Descriptor.
    let dev_mps = unsafe { read_volatile((x.hhdm + data_pa + 7) as *const u8) };
    if speed == 1 && dev_mps >= 8 && u16::from(dev_mps) != ep0_mps {
        ep0_mps = u16::from(dev_mps);
        zero_page(x.hhdm, in_ctx_pa);
        write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 0, 1, 1 << 1); // Add EP0 only
        write_ctx_dw(
            x.hhdm,
            in_ctx_pa,
            x.ctx_size,
            2,
            1,
            (3 << 1) | (4 << 3) | (u32::from(ep0_mps) << 16),
        );
        x.push_cmd(
            in_ctx_pa,
            0,
            (u32::from(slot_id) << 24) | (TRB_EVAL_CTX << 10),
        );
        let _ = x.wait_event(TRB_EVT_CMD_COMP, 250);
    }

    // 4. GET_DESCRIPTOR(Configuration, 9 bytes) to get wTotalLength, then full config descriptor.
    zero_page(x.hhdm, data_pa);
    if !ep0_ctrl_xfer(
        x,
        slot_id,
        ep0_ring_pa,
        &mut ep0_enq,
        &mut ep0_pcs,
        0x80,
        6,
        0x0200,
        0,
        9,
        Some(data_pa),
    ) {
        disable_slot(x, slot_id);
        return None;
    }
    // SAFETY: `data_pa + 2..4` holds `wTotalLength` of the Configuration Descriptor.
    let total_len = unsafe {
        let lo = read_volatile((x.hhdm + data_pa + 2) as *const u8);
        let hi = read_volatile((x.hhdm + data_pa + 3) as *const u8);
        u16::from_le_bytes([lo, hi]).clamp(9, 1024)
    };
    zero_page(x.hhdm, data_pa);
    if !ep0_ctrl_xfer(
        x,
        slot_id,
        ep0_ring_pa,
        &mut ep0_enq,
        &mut ep0_pcs,
        0x80,
        6,
        0x0200,
        0,
        total_len,
        Some(data_pa),
    ) {
        disable_slot(x, slot_id);
        return None;
    }

    let mut desc_buf = [0u8; 1024];
    // SAFETY: `data_pa` holds `total_len <= 1024` bytes of Configuration Descriptor data.
    unsafe {
        let src = (x.hhdm + data_pa) as *const u8;
        for (i, b) in desc_buf[..usize::from(total_len)].iter_mut().enumerate() {
            *b = read_volatile(src.add(i));
        }
    }
    let Some(kbd_if) = parse_boot_kbd_config(&desc_buf[..usize::from(total_len)]) else {
        disable_slot(x, slot_id);
        return None;
    };

    // 5. SET_CONFIGURATION, SET_PROTOCOL(0 = Boot Protocol), SET_IDLE(0, 0).
    if !ep0_ctrl_xfer(
        x,
        slot_id,
        ep0_ring_pa,
        &mut ep0_enq,
        &mut ep0_pcs,
        0x00,
        9, // SET_CONFIGURATION
        u16::from(kbd_if.config_value),
        0,
        0,
        None,
    ) {
        disable_slot(x, slot_id);
        return None;
    }
    if !ep0_ctrl_xfer(
        x,
        slot_id,
        ep0_ring_pa,
        &mut ep0_enq,
        &mut ep0_pcs,
        0x21,
        0x0B, // SET_PROTOCOL (0 = Boot Protocol)
        0,
        u16::from(kbd_if.interface_num),
        0,
        None,
    ) {
        disable_slot(x, slot_id);
        return None;
    }
    // SET_IDLE(0, 0): optional per some bare-metal keyboards; ignore STALL if unsupported.
    let _ = ep0_ctrl_xfer(
        x,
        slot_id,
        ep0_ring_pa,
        &mut ep0_enq,
        &mut ep0_pcs,
        0x21,
        0x0A, // SET_IDLE
        0,
        u16::from(kbd_if.interface_num),
        0,
        None,
    );

    x.slot_id = slot_id;
    Some(kbd_if)
}

/// Issue `Configure Endpoint` for the keyboard's Interrupt IN endpoint and queue the first Normal TRB.
fn configure_kbd_endpoint(
    x: &mut XhciKbd,
    speed: u8,
    kbd_if: BootKbdInterface,
    dev_ctx_pa: u64,
    in_ctx_pa: u64,
) -> bool {
    let dci = kbd_if.dci();
    if dci < 2 || dci > 31 {
        disable_slot(x, x.slot_id);
        return false;
    }
    let Some(int_ring_pa) = alloc_zero_page(x.hhdm) else {
        disable_slot(x, x.slot_id);
        return false;
    };
    let Some(report_pa) = alloc_zero_page(x.hhdm) else {
        disable_slot(x, x.slot_id);
        return false;
    };

    zero_page(x.hhdm, in_ctx_pa);
    // Input Control Context (idx 0): Add Flags = Slot (bit 0) | DCI (bit dci).
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        0,
        1,
        (1 << 0) | (1u32 << dci),
    );
    // Copy live Output Slot Context (dev_ctx idx 0) -> Input Slot Context (in_ctx idx 1).
    for dw in 0..(x.ctx_size / 4) {
        let v = read_ctx_dw(x.hhdm, dev_ctx_pa, x.ctx_size, 0, dw);
        write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 1, dw, v);
    }
    // Update Context Entries (bits 31:27 of Slot Context dword 0) to at least `dci`.
    let slot_dw0 = read_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 1, 0);
    let old_entries = (slot_dw0 >> 27) & 0x1F;
    let new_entries = old_entries.max(u32::from(dci));
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        1,
        0,
        (slot_dw0 & !(0x1F << 27)) | (new_entries << 27),
    );

    // Interrupt IN Endpoint Context at Input Context entry `1 + dci`.
    let ep_idx = 1 + usize::from(dci);
    let mps = u32::from(kbd_if.max_packet_size.clamp(8, 64));
    let xhci_int = u32::from(xhci_interrupt_interval(speed, kbd_if.interval));
    write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, ep_idx, 0, xhci_int << 16);
    // CErr=3 (bits 2:1), EP Type=7 Interrupt IN (bits 5:3), MaxPacketSize (bits 31:16).
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        ep_idx,
        1,
        (3 << 1) | (7 << 3) | (mps << 16),
    );
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        ep_idx,
        2,
        (int_ring_pa as u32) | 1,
    );
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        ep_idx,
        3,
        (int_ring_pa >> 32) as u32,
    );
    // Average TRB Length = 8 (bits 15:0), Max ESIT Payload Lo = mps (bits 31:16).
    write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, ep_idx, 4, 8 | (mps << 16));

    x.push_cmd(
        in_ctx_pa,
        0,
        (u32::from(x.slot_id) << 24) | (TRB_CONFIG_EP << 10),
    );
    let Some(ev) = x.wait_event(TRB_EVT_CMD_COMP, 250) else {
        disable_slot(x, x.slot_id);
        return false;
    };
    if ((ev.status >> 24) & 0xFF) != CC_SUCCESS {
        disable_slot(x, x.slot_id);
        return false;
    }

    x.dci = dci;
    x.int_ring_pa = int_ring_pa;
    x.int_enq = 0;
    x.int_pcs = true;
    x.report_pa = report_pa;
    x.queue_int_in_trb();
    true
}

/// Submit a synchronous USB Control Transfer on EP0 (Setup + optional Data + Status) and wait
/// for its Transfer Event completion.
#[allow(clippy::too_many_arguments)]
fn ep0_ctrl_xfer(
    x: &mut XhciKbd,
    slot_id: u8,
    ep0_ring_pa: u64,
    enq: &mut usize,
    pcs: &mut bool,
    bm_request_type: u8,
    b_request: u8,
    w_value: u16,
    w_index: u16,
    w_length: u16,
    data_pa: Option<u64>,
) -> bool {
    let dir_in = (bm_request_type & 0x80) != 0;
    let trt: u32 = if w_length == 0 {
        0 // No Data Stage
    } else if dir_in {
        3 // IN Data Stage
    } else {
        2 // OUT Data Stage
    };
    let setup_bytes: [u8; 8] = [
        bm_request_type,
        b_request,
        (w_value & 0xFF) as u8,
        (w_value >> 8) as u8,
        (w_index & 0xFF) as u8,
        (w_index >> 8) as u8,
        (w_length & 0xFF) as u8,
        (w_length >> 8) as u8,
    ];
    let setup_param = u64::from_le_bytes(setup_bytes);

    push_ep_trb(
        x.hhdm,
        ep0_ring_pa,
        enq,
        pcs,
        setup_param,
        8,
        (TRB_SETUP << 10) | (1 << 6) /* IDT */ | (trt << 16),
    );
    if w_length > 0 {
        if let Some(dpa) = data_pa {
            push_ep_trb(
                x.hhdm,
                ep0_ring_pa,
                enq,
                pcs,
                dpa,
                u32::from(w_length),
                (TRB_DATA << 10) | (u32::from(dir_in) << 16),
            );
        }
    }
    let status_dir = u32::from(!(w_length > 0 && dir_in));
    push_ep_trb(
        x.hhdm,
        ep0_ring_pa,
        enq,
        pcs,
        0,
        0,
        (TRB_STATUS << 10) | (1 << 5) /* IOC */ | (status_dir << 16),
    );
    x.ring_doorbell(slot_id, 1); // DCI 1 = EP0

    let Some(ev) = x.wait_event(TRB_EVT_TRANSFER, 250) else {
        return false;
    };
    let cc = (ev.status >> 24) & 0xFF;
    cc == CC_SUCCESS || cc == CC_SHORT_PKT
}

fn push_ep_trb(
    hhdm: u64,
    ring_pa: u64,
    enq: &mut usize,
    pcs: &mut bool,
    param: u64,
    status: u32,
    control_no_cycle: u32,
) {
    let dst = (hhdm + ring_pa) as *mut Trb;
    let trb = Trb {
        param,
        status,
        control: control_no_cycle | u32::from(*pcs),
    };
    // SAFETY: `ring_pa` is a 4 KiB DMA frame holding `RING_TRBS` TRBs.
    unsafe {
        write_volatile(dst.add(*enq), trb);
    }
    *enq += 1;
    if *enq == RING_LINK_IDX {
        let link = Trb {
            param: ring_pa,
            status: 0,
            control: (TRB_LINK << 10) | (1 << 1) | u32::from(*pcs),
        };
        // SAFETY: index `RING_LINK_IDX` is the last TRB in the 4 KiB transfer ring page.
        unsafe {
            write_volatile(dst.add(RING_LINK_IDX), link);
        }
        *enq = 0;
        *pcs = !*pcs;
    }
}

fn disable_slot(x: &mut XhciKbd, slot_id: u8) {
    x.push_cmd(0, 0, (u32::from(slot_id) << 24) | (TRB_DISABLE_SLOT << 10));
    let _ = x.wait_event(TRB_EVT_CMD_COMP, 100);
    // SAFETY: clearing `DCBAA[slot_id]` after slot teardown.
    unsafe {
        write_volatile(
            ((x.hhdm + x.dcbaa_pa) as *mut u64).add(usize::from(slot_id)),
            0,
        );
    }
}

/// Perform xHCI BIOS-to-OS handoff (`USBLEGSUP`, extended capability ID 1) with a bounded timeout.
fn bios_handoff(base: u64, xecp: u64) {
    if xecp == 0 {
        return;
    }
    let mut off = xecp * 4;
    for _ in 0..64 {
        // SAFETY: `base + off` is an xHCI Extended Capability register within BAR0.
        let val = unsafe { read_volatile((base + off) as *const u32) };
        if val == 0xFFFF_FFFF {
            break;
        }
        let cap_id = val & 0xFF;
        if cap_id == 1 {
            // USBLEGSUP: bit 16 = HC_BIOS_OWNED, bit 24 = HC_OS_OWNED.
            if (val & (1 << 16)) != 0 {
                // SAFETY: writing `HC_OS_OWNED` requests BIOS handoff per xHCI §4.22.1.
                unsafe {
                    write_volatile((base + off) as *mut u32, val | (1 << 24));
                }
                if !wait_mmio_cond(base + off, 1 << 16, 0, 500) {
                    // Force-clear BIOS owned if firmware failed to release within timeout.
                    // SAFETY: bounded fallback clear of `HC_BIOS_OWNED`.
                    unsafe {
                        write_volatile((base + off) as *mut u32, (val & !(1 << 16)) | (1 << 24));
                    }
                }
            }
            // Disable all legacy SMI enables in USBLEGCTLSTS (+4).
            // SAFETY: `USBLEGCTLSTS` sits immediately after `USBLEGSUP`.
            unsafe {
                write_volatile((base + off + 4) as *mut u32, 0);
            }
            break;
        }
        let next = u64::from((val >> 8) & 0xFF);
        if next == 0 {
            break;
        }
        off += next * 4;
    }
}

fn read_ctx_dw(hhdm: u64, base_pa: u64, ctx_size: usize, ctx_idx: usize, dw: usize) -> u32 {
    let addr = hhdm + base_pa + (ctx_idx * ctx_size + dw * 4) as u64;
    // SAFETY: `base_pa` is a 4 KiB DMA page holding xHCI context entries.
    unsafe { read_volatile(addr as *const u32) }
}

fn write_ctx_dw(hhdm: u64, base_pa: u64, ctx_size: usize, ctx_idx: usize, dw: usize, val: u32) {
    let addr = hhdm + base_pa + (ctx_idx * ctx_size + dw * 4) as u64;
    // SAFETY: `base_pa` is a 4 KiB DMA page holding xHCI context entries.
    unsafe { write_volatile(addr as *mut u32, val) }
}

fn alloc_zero_page(hhdm: u64) -> Option<u64> {
    let pa = crate::memory::FRAMES.lock().as_mut()?.alloc()?;
    zero_page(hhdm, pa);
    Some(pa)
}

fn zero_page(hhdm: u64, pa: u64) {
    // SAFETY: `pa` is a dedicated 4 KiB kernel-owned DMA frame mapped via HHDM.
    unsafe {
        core::ptr::write_bytes((hhdm + pa) as *mut u8, 0, 4096);
    }
}

fn wait_mmio_cond(addr: u64, mask: u32, want: u32, timeout_ms: u64) -> bool {
    let deadline = rdtsc().wrapping_add(ms_to_tsc(timeout_ms));
    while (rdtsc().wrapping_sub(deadline) as i64) < 0 {
        // SAFETY: `addr` is a mapped xHCI MMIO register.
        let v = unsafe { read_volatile(addr as *const u32) };
        if (v & mask) == want {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn delay_ms(ms: u64) {
    let deadline = rdtsc().wrapping_add(ms_to_tsc(ms));
    while (rdtsc().wrapping_sub(deadline) as i64) < 0 {
        core::hint::spin_loop();
    }
}

fn ms_to_tsc(ms: u64) -> u64 {
    let khz = u64::from(crate::cpuid::tsc_khz().max(1_000_000));
    khz.saturating_mul(ms)
}

fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: `rdtsc` is a side-effect-free timestamp counter read at CPL 0.
    unsafe {
        asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack));
    }
    (u64::from(hi) << 32) | u64::from(lo)
}

/// Scan PCI buses `0..=255` for xHCI controllers (`class=0x0C, subclass=0x03, prog_if=0x30`).
fn scan_pci_xhci(out: &mut [(u8, u8, u8, u16, u16, u64)]) -> usize {
    let mut n = 0usize;
    for bus in 0..=255u8 {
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
                if class == 0x0C && subclass == 0x03 && prog_if == 0x30 {
                    let bar0_lo = pci_read(bus, dev, func, 0x10);
                    if (bar0_lo & 1) == 0 {
                        let bar0_pa = if (bar0_lo & 0x6) == 0x4 {
                            let bar0_hi = pci_read(bus, dev, func, 0x14);
                            (u64::from(bar0_hi) << 32) | u64::from(bar0_lo & !0xFu32)
                        } else {
                            u64::from(bar0_lo & !0xFu32)
                        };
                        if bar0_pa != 0 && n < out.len() {
                            out[n] = (
                                bus,
                                dev,
                                func,
                                (id & 0xFFFF) as u16,
                                (id >> 16) as u16,
                                bar0_pa,
                            );
                            n += 1;
                            if n == out.len() {
                                return n;
                            }
                        }
                    }
                }
                if func == 0 {
                    let hdr = (pci_read(bus, dev, 0, 0x0C) >> 16) & 0xFF;
                    if (hdr & 0x80) == 0 {
                        break;
                    }
                }
            }
        }
    }
    n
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
