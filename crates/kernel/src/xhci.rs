//! Polling-mode xHCI (USB 3.x/2.0) + USB HID Boot-Protocol Keyboard (`protocol=0x01`) and
//! Mouse (`protocol=0x02`) driver.
//!
//! Designed for bare-metal UEFI hosts without legacy PS/2 i8042 or COM1 serial (e.g. AM5/Ryzen)
//! and verified under QEMU (`-device qemu-xhci -device usb-kbd -device usb-mouse`). Strictly
//! polling-mode (no MSI/MSI-X): enumerates direct-attached root-hub Boot-Protocol keyboards and
//! mice across up to 4 PCI xHCI controllers (supporting separate root-hub ports/slots as well as
//! composite keyboard+mouse HID devices). Pipelines 8 Interrupt IN TRBs per endpoint so fast
//! hotkey chords (`Ctrl+Shift+Q` / `Ctrl+Shift+E`) and mouse motion are never dropped during
//! guest slices or blits. Feeds ASCII into `Hc::ConsoleRead` (`dom0>`) and Set-1 keyboard /
//! PS/2 mouse AUX bytes into `FOCUS_POLL_HID`.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, Ordering, fence};

use crate::smp::IrqSpinLock;
use virtio_modern::hid_kbd::{
    BootKbdInterface, HidKbdState, encode_console_bytes, encode_set1, xhci_interrupt_interval,
};
use virtio_modern::hid_mouse::{BootMouseInterface, HidMouseState, parse_boot_hid_config};

const PCI_CONFIG_ADDR: u16 = 0x0CF8;
const PCI_CONFIG_DATA: u16 = 0x0CFC;

/// Maximum PCI xHCI controllers managed simultaneously (handles AM5 boards where keyboard and
/// mouse sit on different xHCI host controllers).
const MAX_CTRLS: usize = 4;

/// Number of TRBs per 4 KiB ring page (`4096 / 16 = 256`).
const RING_TRBS: usize = 256;
/// Last slot in a Command or Transfer ring holds the Link TRB back to index 0.
const RING_LINK_IDX: usize = RING_TRBS - 1;
/// Number of Interrupt IN Normal TRBs kept pipelined in hardware per HID endpoint.
const PIPE_DEPTH: usize = 8;
/// Byte stride between DMA report slots inside a 4 KiB `report_pa` page (`4096 / 64 = 64` slots).
const REPORT_SLOT_STRIDE: usize = 64;
const REPORT_SLOTS: usize = 4096 / REPORT_SLOT_STRIDE;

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

    fn free(&self) -> usize {
        N - self.len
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

/// One pipelined Interrupt IN HID endpoint (keyboard or mouse) bound to an xHCI controller.
#[derive(Clone, Copy)]
struct HidEndpoint {
    slot_id: u8,
    dci: u8,
    xfer_len: u16,
    ring_pa: u64,
    report_pa: u64,
    enq: usize,
    pcs: bool,
    deq: usize,
}

/// One active polling-mode xHCI host controller with optional Boot Keyboard and/or Boot Mouse.
struct XhciCtrl {
    hhdm: u64,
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
    kbd: Option<HidEndpoint>,
    mouse: Option<HidEndpoint>,
}

/// Global xHCI HID driver state across all active controllers.
struct XhciHidHub {
    ctrls: [Option<XhciCtrl>; MAX_CTRLS],
    num_ctrls: usize,
    has_kbd: bool,
    has_mouse: bool,
    kbd_state: HidKbdState,
    mouse_state: HidMouseState,
    mode: ConsumerMode,
    ascii_q: ByteQueue<128>,
    set1_q: ByteQueue<256>,
    /// Always stores complete 3-byte PS/2 mouse packets (`192 = 64 * 3`).
    mouse_q: ByteQueue<192>,
    /// Remaining bytes (`0..=2`) of an in-progress 3-byte mouse packet being drained by `FOCUS_POLL_HID`.
    mouse_pkt_rem: u8,
}

impl XhciHidHub {
    const fn new() -> Self {
        Self {
            ctrls: [const { None }; MAX_CTRLS],
            num_ctrls: 0,
            has_kbd: false,
            has_mouse: false,
            kbd_state: HidKbdState::new(),
            mouse_state: HidMouseState::new(),
            mode: ConsumerMode::Ascii,
            ascii_q: ByteQueue::new(),
            set1_q: ByteQueue::new(),
            mouse_q: ByteQueue::new(),
            mouse_pkt_rem: 0,
        }
    }

    fn poll_all(&mut self) {
        let mode = self.mode;
        for ctrl_opt in &mut self.ctrls[..self.num_ctrls] {
            let Some(ctrl) = ctrl_opt.as_mut() else {
                continue;
            };
            ctrl.poll_events(
                mode,
                &mut self.kbd_state,
                &mut self.mouse_state,
                &mut self.ascii_q,
                &mut self.set1_q,
                &mut self.mouse_q,
            );
        }
    }
}

/// Fast-path flag: false when no xHCI HID device was enumerated at boot (1-instruction check).
static XHCI_READY: AtomicBool = AtomicBool::new(false);
static XHCI_STATE: IrqSpinLock<XhciHidHub> = IrqSpinLock::new(XhciHidHub::new());

/// Probe PCI for xHCI controllers (`class=0x0C, subclass=0x03, prog_if=0x30`), initialize them,
/// and bind direct-attached USB HID Boot-Protocol Keyboard (`protocol=0x01`) and Mouse
/// (`protocol=0x02`) endpoints (separate slots/controllers or composite devices). Never panics.
pub fn init(hhdm: u64) {
    let mut found = [(0u8, 0u8, 0u8, 0u16, 0u16, 0u64); MAX_CTRLS];
    let n_ctrl = scan_pci_xhci(&mut found);
    if n_ctrl == 0 {
        arch_x86_64::serial_println!("[xhci] no controller (no keyboard/mouse)");
        return;
    }

    let mut hub = XHCI_STATE.lock();
    for &(bus, dev, func, vid, pid, bar0_pa) in &found[..n_ctrl] {
        if hub.has_kbd && hub.has_mouse {
            break;
        }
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

        let want_kbd = !hub.has_kbd;
        let want_mouse = !hub.has_mouse;
        if let Some(ctrl) = init_controller(hhdm, bus, dev, func, bar0_pa, want_kbd, want_mouse) {
            if ctrl.kbd.is_some() {
                hub.has_kbd = true;
            }
            if ctrl.mouse.is_some() {
                hub.has_mouse = true;
            }
            let idx = hub.num_ctrls;
            if idx < MAX_CTRLS {
                hub.ctrls[idx] = Some(ctrl);
                hub.num_ctrls += 1;
            }
        }
    }

    if hub.has_kbd || hub.has_mouse {
        XHCI_READY.store(true, Ordering::Release);
    }
    if !hub.has_kbd {
        arch_x86_64::serial_println!("[xhci] no keyboard");
        crate::fb::early_log_args(format_args!("[xhci] no keyboard"));
    }
    if !hub.has_mouse {
        arch_x86_64::serial_println!("[xhci] no mouse");
    }
}

/// Clear queued keystrokes and mouse packets when focus switches between `dom0>` and a guest.
pub fn clear_queues() {
    if !XHCI_READY.load(Ordering::Acquire) {
        return;
    }
    let mut hub = XHCI_STATE.lock();
    hub.ascii_q.clear();
    hub.set1_q.clear();
    hub.mouse_q.clear();
    hub.mouse_pkt_rem = 0;
}

/// Non-blocking poll for one ASCII/VT100 console byte (called by `Hc::ConsoleRead` when
/// `FOCUSED_DOM == FOCUS_NONE`, i.e. at `dom0>`).
pub fn try_read_ascii() -> Option<u8> {
    if !XHCI_READY.load(Ordering::Acquire) {
        return None;
    }
    let mut hub = XHCI_STATE.lock();
    if !hub.has_kbd {
        return None;
    }
    if hub.mode != ConsumerMode::Ascii {
        hub.mode = ConsumerMode::Ascii;
        hub.ascii_q.clear();
    }
    hub.poll_all();
    hub.ascii_q.pop()
}

/// Non-blocking background Event Ring drain (called during `SMP_RUN_POLL` while an AP runs a
/// guest slice) so USB HID keyboard/mouse reports are captured into the kernel queues even
/// while the focused domain is temporarily off `TABLE`.
pub fn poll_bg() {
    if !XHCI_READY.load(Ordering::Acquire) {
        return;
    }
    let mut hub = XHCI_STATE.lock();
    if crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed) != hv_abi::FOCUS_NONE
        && hub.mode != ConsumerMode::Set1
    {
        hub.mode = ConsumerMode::Set1;
        hub.set1_q.clear();
        hub.mouse_q.clear();
        hub.mouse_pkt_rem = 0;
    }
    hub.poll_all();
}

/// Non-blocking poll for one HID byte in `FOCUS_POLL_HID` wire format:
/// - Keyboard PS/2 Set-1 scancode byte: `byte` (bit 8 = 0)
/// - Mouse PS/2 packet byte: `byte | (1 << 8)` (bit 8 = 1, emitted atomically in 3-byte frames)
pub fn try_read_hid() -> Option<u64> {
    if !XHCI_READY.load(Ordering::Acquire) {
        return None;
    }
    let mut hub = XHCI_STATE.lock();
    if hub.mode != ConsumerMode::Set1 {
        hub.mode = ConsumerMode::Set1;
        hub.set1_q.clear();
        hub.mouse_q.clear();
        hub.mouse_pkt_rem = 0;
    }
    hub.poll_all();

    if hub.mouse_pkt_rem > 0 {
        if let Some(b) = hub.mouse_q.pop() {
            hub.mouse_pkt_rem -= 1;
            return Some(u64::from(b) | (1 << 8));
        }
        hub.mouse_pkt_rem = 0;
    }
    if let Some(b) = hub.set1_q.pop() {
        return Some(u64::from(b));
    }
    if hub.mouse_q.len >= 3 {
        if let Some(b) = hub.mouse_q.pop() {
            hub.mouse_pkt_rem = 2;
            return Some(u64::from(b) | (1 << 8));
        }
    }
    None
}

impl XhciCtrl {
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

    /// Enqueue one Normal Interrupt IN TRB for `ep` into its ring slot `ep.enq`, targeting its
    /// dedicated 64-byte DMA slot `ep.report_pa + (ep.enq % REPORT_SLOTS) * REPORT_SLOT_STRIDE`.
    fn queue_ep_trb(hhdm: u64, db_base: u64, ep: &mut HidEndpoint, ring_db: bool) {
        let buf_pa = ep.report_pa + ((ep.enq % REPORT_SLOTS) * REPORT_SLOT_STRIDE) as u64;
        let trb = Trb {
            param: buf_pa,
            status: u32::from(ep.xfer_len),
            // TRB_NORMAL | IOC (bit 5) | ISP (bit 2) | cycle
            control: (TRB_NORMAL << 10) | (1 << 5) | (1 << 2) | u32::from(ep.pcs),
        };
        let dst = (hhdm + ep.ring_pa) as *mut Trb;
        // SAFETY: `ep.ring_pa` is a 4 KiB DMA frame holding `RING_TRBS` Transfer TRBs.
        unsafe {
            write_volatile(dst.add(ep.enq), trb);
        }
        ep.enq += 1;
        if ep.enq == RING_LINK_IDX {
            let link = Trb {
                param: ep.ring_pa,
                status: 0,
                control: (TRB_LINK << 10) | (1 << 1) | u32::from(ep.pcs),
            };
            // SAFETY: index `RING_LINK_IDX` is the last TRB in the 4 KiB transfer ring page.
            unsafe {
                write_volatile(dst.add(RING_LINK_IDX), link);
            }
            ep.enq = 0;
            ep.pcs = !ep.pcs;
        }
        if ring_db {
            fence(Ordering::SeqCst);
            // SAFETY: `db_base + slot_id * 4` is the xHCI doorbell register for this slot.
            unsafe {
                write_volatile(
                    (db_base + u64::from(ep.slot_id) * 4) as *mut u32,
                    u32::from(ep.dci),
                );
            }
        }
    }

    fn prime_ep(&self, ep: &mut HidEndpoint) {
        for _ in 0..PIPE_DEPTH {
            Self::queue_ep_trb(self.hhdm, self.db_base, ep, false);
        }
        self.ring_doorbell(ep.slot_id, u32::from(ep.dci));
    }

    /// Resolve the completed TRB index (`0..RING_LINK_IDX`) from `ev.param` (falling back to
    /// `ep.deq` if out of range) and advance `ep.deq`.
    fn completed_slot(ep: &mut HidEndpoint, ev_param: u64) -> usize {
        let idx = if ev_param >= ep.ring_pa
            && ev_param < ep.ring_pa + (RING_LINK_IDX as u64) * 16
            && (ev_param - ep.ring_pa) % 16 == 0
        {
            ((ev_param - ep.ring_pa) / 16) as usize
        } else {
            ep.deq
        };
        ep.deq = (idx + 1) % RING_LINK_IDX;
        idx % REPORT_SLOTS
    }

    /// Non-blocking Event Ring poll: drains completed Transfer Events for both keyboard and mouse
    /// endpoints on this controller and immediately re-arms their pipelined Interrupt IN rings.
    fn poll_events(
        &mut self,
        mode: ConsumerMode,
        kbd_state: &mut HidKbdState,
        mouse_state: &mut HidMouseState,
        ascii_q: &mut ByteQueue<128>,
        set1_q: &mut ByteQueue<256>,
        mouse_q: &mut ByteQueue<192>,
    ) {
        for _ in 0..64 {
            let Some(ev) = self.pop_event() else {
                break;
            };
            let kind = (ev.control >> 10) & 0x3F;
            if kind != TRB_EVT_TRANSFER {
                continue;
            }
            let ev_slot = ((ev.control >> 24) & 0xFF) as u8;
            let ev_dci = ((ev.control >> 16) & 0x1F) as u8;
            let cc = (ev.status >> 24) & 0xFF;
            let residual = (ev.status & 0x00FF_FFFF) as usize;

            if let Some(ref mut ep) = self.kbd
                && ev_slot == ep.slot_id
                && ev_dci == ep.dci
            {
                let slot = Self::completed_slot(ep, ev.param);
                if cc == CC_SUCCESS || cc == CC_SHORT_PKT {
                    let received = usize::from(ep.xfer_len).saturating_sub(residual);
                    if received >= 8 {
                        let mut report = [0u8; 8];
                        let src = (self.hhdm + ep.report_pa + (slot * REPORT_SLOT_STRIDE) as u64)
                            as *const u8;
                        // SAFETY: `report_pa` slot was just written by the xHCI controller.
                        unsafe {
                            for (i, b) in report.iter_mut().enumerate() {
                                *b = read_volatile(src.add(i));
                            }
                        }
                        let diff = kbd_state.process_report(report);
                        for &tr in diff.slice() {
                            match mode {
                                ConsumerMode::Ascii => {
                                    let mut cbuf = [0u8; 4];
                                    let n = encode_console_bytes(tr, &mut cbuf);
                                    for &b in &cbuf[..n] {
                                        ascii_q.push(b);
                                    }
                                }
                                ConsumerMode::Set1 => {
                                    let mut s1 = [0u8; 2];
                                    let n = encode_set1(tr, &mut s1);
                                    for &b in &s1[..n] {
                                        set1_q.push(b);
                                    }
                                }
                            }
                        }
                    }
                }
                Self::queue_ep_trb(self.hhdm, self.db_base, ep, true);
                continue;
            }

            if let Some(ref mut ep) = self.mouse
                && ev_slot == ep.slot_id
                && ev_dci == ep.dci
            {
                let slot = Self::completed_slot(ep, ev.param);
                if cc == CC_SUCCESS || cc == CC_SHORT_PKT {
                    let received = usize::from(ep.xfer_len).saturating_sub(residual);
                    let take = received.min(8);
                    if take >= 3 {
                        let mut report = [0u8; 8];
                        let src = (self.hhdm + ep.report_pa + (slot * REPORT_SLOT_STRIDE) as u64)
                            as *const u8;
                        // SAFETY: `report_pa` slot was just written by the xHCI controller.
                        unsafe {
                            for (i, b) in report[..take].iter_mut().enumerate() {
                                *b = read_volatile(src.add(i));
                            }
                        }
                        if let Some(pkt) = mouse_state.process_report(&report[..take]) {
                            if mode == ConsumerMode::Set1 && mouse_q.free() >= 3 {
                                mouse_q.push(pkt[0]);
                                mouse_q.push(pkt[1]);
                                mouse_q.push(pkt[2]);
                            }
                        }
                    }
                }
                Self::queue_ep_trb(self.hhdm, self.db_base, ep, true);
            }
        }
    }
}

/// Initialize one PCI xHCI controller and enumerate all root-hub ports for a Boot Keyboard
/// (`want_kbd`) and/or Boot Mouse (`want_mouse`). Returns `Some(XhciCtrl)` if at least one
/// requested HID device was bound on this controller; otherwise halts it cleanly.
#[allow(clippy::too_many_arguments)]
fn init_controller(
    hhdm: u64,
    bus: u8,
    dev: u8,
    func: u8,
    bar0_pa: u64,
    mut want_kbd: bool,
    mut want_mouse: bool,
) -> Option<XhciCtrl> {
    if bar0_pa == 0 || (!want_kbd && !want_mouse) {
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

    let mut x = XhciCtrl {
        hhdm,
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
        kbd: None,
        mouse: None,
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

    // Scratch buffers reused across probes (only Input Context and EP0 data buffer are temporary;
    // every bound slot gets its own persistent Output Device Context and EP0 ring!).
    let in_ctx_pa = alloc_zero_page(hhdm)?;
    let data_pa = alloc_zero_page(hhdm)?;
    let mut scratch_dev_ctx = alloc_zero_page(hhdm)?;
    let mut scratch_ep0_ring = alloc_zero_page(hhdm)?;

    // 5. Enumerate all root-hub ports until both keyboard and mouse are found (or ports exhausted).
    for port in 0..x.max_ports {
        if !want_kbd && !want_mouse {
            break;
        }
        let portsc_addr = op_base + 0x400 + (port as u64) * 0x10;
        let portsc = x.read32(portsc_addr);
        if (portsc & 1) == 0 {
            continue; // CCS == 0: nothing attached
        }
        let pre_speed = ((portsc >> 10) & 0xF) as u8;
        if pre_speed != 4 || (portsc & (1 << 1)) == 0 {
            let preserve = portsc & 0x0E00_0200;
            x.write32(portsc_addr, preserve | (1 << 9) | (1 << 4)); // PP | PR
            let deadline = rdtsc().wrapping_add(ms_to_tsc(150));
            while (rdtsc().wrapping_sub(deadline) as i64) < 0 {
                let st = x.read32(portsc_addr);
                if (st & (1 << 4)) == 0 && (st & (1 << 1)) != 0 {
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

        if let Some((slot_id, kbd_if, mouse_if)) = probe_port_for_hid(
            &mut x,
            port as u8,
            speed,
            want_kbd,
            want_mouse,
            scratch_dev_ctx,
            in_ctx_pa,
            scratch_ep0_ring,
            data_pa,
        ) {
            let (bound_kbd, bound_mouse) = configure_hid_endpoints(
                &mut x,
                slot_id,
                speed,
                kbd_if,
                mouse_if,
                scratch_dev_ctx,
                in_ctx_pa,
            );
            if bound_kbd || bound_mouse {
                if let (true, Some(k)) = (bound_kbd, kbd_if) {
                    want_kbd = false;
                    arch_x86_64::serial_println!(
                        "[xhci] kbd slot={} port={} ep={:#x} mps={} speed={}",
                        slot_id,
                        port + 1,
                        k.ep_addr,
                        k.max_packet_size,
                        speed
                    );
                    crate::fb::early_log_args(format_args!(
                        "[xhci] kbd slot={} port={} ep={:#x} speed={}",
                        slot_id,
                        port + 1,
                        k.ep_addr,
                        speed
                    ));
                }
                if let (true, Some(m)) = (bound_mouse, mouse_if) {
                    want_mouse = false;
                    arch_x86_64::serial_println!(
                        "[xhci] mouse slot={} port={} ep={:#x} mps={} speed={}",
                        slot_id,
                        port + 1,
                        m.ep_addr,
                        m.max_packet_size,
                        speed
                    );
                    crate::fb::early_log_args(format_args!(
                        "[xhci] mouse slot={} port={} ep={:#x} speed={}",
                        slot_id,
                        port + 1,
                        m.ep_addr,
                        speed
                    ));
                }
                // This slot now permanently owns `scratch_dev_ctx` and `scratch_ep0_ring` in
                // `DCBAA[slot_id]`; allocate fresh pages if we still need to probe another port.
                if want_kbd || want_mouse {
                    let Some(new_dc) = alloc_zero_page(hhdm) else {
                        break;
                    };
                    let Some(new_ep0) = alloc_zero_page(hhdm) else {
                        break;
                    };
                    scratch_dev_ctx = new_dc;
                    scratch_ep0_ring = new_ep0;
                }
            }
        }
    }

    if x.kbd.is_some() || x.mouse.is_some() {
        // Prime Interrupt IN rings ONLY after port enumeration finishes so already-bound
        // devices never emit Transfer Events during subsequent ports' EP0 control transfers.
        if let Some(mut ep) = x.kbd {
            x.prime_ep(&mut ep);
            x.kbd = Some(ep);
        }
        if let Some(mut ep) = x.mouse {
            x.prime_ep(&mut ep);
            x.mouse = Some(ep);
        }
        Some(x)
    } else {
        // Nothing bound on this controller: halt it cleanly before trying the next one.
        x.write32(op_base, 0);
        None
    }
}

/// Enable a slot, address the device on `port` (0-based), read Device + Configuration descriptors,
/// and configure Boot Protocol on any matching wanted Keyboard (`protocol=0x01`) and/or Mouse
/// (`protocol=0x02`) interfaces.
#[allow(clippy::too_many_arguments)]
fn probe_port_for_hid(
    x: &mut XhciCtrl,
    port: u8,
    speed: u8,
    want_kbd: bool,
    want_mouse: bool,
    dev_ctx_pa: u64,
    in_ctx_pa: u64,
    ep0_ring_pa: u64,
    data_pa: u64,
) -> Option<(u8, Option<BootKbdInterface>, Option<BootMouseInterface>)> {
    x.push_cmd(0, 0, TRB_ENABLE_SLOT << 10);
    let ev = x.wait_event(TRB_EVT_CMD_COMP, 250)?;
    if ((ev.status >> 24) & 0xFF) != CC_SUCCESS {
        return None;
    }
    let slot_id = ((ev.control >> 24) & 0xFF) as u8;
    if slot_id == 0 || usize::from(slot_id) > x.max_slots {
        return None;
    }

    zero_page(x.hhdm, dev_ctx_pa);
    zero_page(x.hhdm, in_ctx_pa);
    zero_page(x.hhdm, ep0_ring_pa);
    zero_page(x.hhdm, data_pa);

    // SAFETY: `slot_id <= max_slots <= 32` fits well inside the 4 KiB DCBAA frame.
    unsafe {
        write_volatile(
            ((x.hhdm + x.dcbaa_pa) as *mut u64).add(usize::from(slot_id)),
            dev_ctx_pa,
        );
    }

    let mut ep0_mps: u16 = match speed {
        1 | 2 => 8,
        3 => 64,
        4 => 512,
        _ => 8,
    };

    write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 0, 1, (1 << 0) | (1 << 1));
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
        write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 0, 1, 1 << 1);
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

    let parsed = parse_boot_hid_config(&desc_buf[..usize::from(total_len)]);
    let kbd_if = if want_kbd { parsed.kbd } else { None };
    let mouse_if = if want_mouse { parsed.mouse } else { None };
    if kbd_if.is_none() && mouse_if.is_none() {
        disable_slot(x, slot_id);
        return None;
    }

    let config_value = kbd_if
        .map(|k| k.config_value)
        .or_else(|| mouse_if.map(|m| m.config_value))
        .unwrap_or(1);

    if !ep0_ctrl_xfer(
        x,
        slot_id,
        ep0_ring_pa,
        &mut ep0_enq,
        &mut ep0_pcs,
        0x00,
        9, // SET_CONFIGURATION
        u16::from(config_value),
        0,
        0,
        None,
    ) {
        disable_slot(x, slot_id);
        return None;
    }

    if let Some(k) = kbd_if {
        // SET_PROTOCOL(0 = Boot Protocol)
        if !ep0_ctrl_xfer(
            x,
            slot_id,
            ep0_ring_pa,
            &mut ep0_enq,
            &mut ep0_pcs,
            0x21,
            0x0B,
            0,
            u16::from(k.interface_num),
            0,
            None,
        ) {
            disable_slot(x, slot_id);
            return None;
        }
        // SET_IDLE(0, 0): optional on some bare-metal keyboards; ignore STALL.
        let _ = ep0_ctrl_xfer(
            x,
            slot_id,
            ep0_ring_pa,
            &mut ep0_enq,
            &mut ep0_pcs,
            0x21,
            0x0A,
            0,
            u16::from(k.interface_num),
            0,
            None,
        );
    }

    if let Some(m) = mouse_if {
        // SET_PROTOCOL(0 = Boot Protocol) on the mouse interface (ignore STALL on quirk mice
        // that already default to 3/4-byte boot reports, though QEMU and standard mice ACK it).
        let _ = ep0_ctrl_xfer(
            x,
            slot_id,
            ep0_ring_pa,
            &mut ep0_enq,
            &mut ep0_pcs,
            0x21,
            0x0B,
            0,
            u16::from(m.interface_num),
            0,
            None,
        );
        let _ = ep0_ctrl_xfer(
            x,
            slot_id,
            ep0_ring_pa,
            &mut ep0_enq,
            &mut ep0_pcs,
            0x21,
            0x0A,
            0,
            u16::from(m.interface_num),
            0,
            None,
        );
    }

    Some((slot_id, kbd_if, mouse_if))
}

/// Issue `Configure Endpoint` for one or both (composite) HID Interrupt IN endpoints on `slot_id`
/// and prime each ring with `PIPE_DEPTH` Normal TRBs.
#[allow(clippy::too_many_arguments)]
fn configure_hid_endpoints(
    x: &mut XhciCtrl,
    slot_id: u8,
    speed: u8,
    kbd_if: Option<BootKbdInterface>,
    mouse_if: Option<BootMouseInterface>,
    dev_ctx_pa: u64,
    in_ctx_pa: u64,
) -> (bool, bool) {
    let mut kbd_ep: Option<HidEndpoint> = None;
    let mut mouse_ep: Option<HidEndpoint> = None;
    let mut add_flags: u32 = 1 << 0; // Slot Context
    let mut max_dci: u32 = 1;

    if let Some(k) = kbd_if {
        let dci = k.dci();
        if (2..=31).contains(&dci)
            && let (Some(ring_pa), Some(report_pa)) =
                (alloc_zero_page(x.hhdm), alloc_zero_page(x.hhdm))
        {
            add_flags |= 1u32 << dci;
            max_dci = max_dci.max(u32::from(dci));
            kbd_ep = Some(HidEndpoint {
                slot_id,
                dci,
                xfer_len: k.max_packet_size.clamp(8, 64),
                ring_pa,
                report_pa,
                enq: 0,
                pcs: true,
                deq: 0,
            });
        }
    }

    if let Some(m) = mouse_if {
        let dci = m.dci();
        let dup_dci = kbd_ep.is_some_and(|k| k.dci == dci);
        if !dup_dci
            && (2..=31).contains(&dci)
            && let (Some(ring_pa), Some(report_pa)) =
                (alloc_zero_page(x.hhdm), alloc_zero_page(x.hhdm))
        {
            add_flags |= 1u32 << dci;
            max_dci = max_dci.max(u32::from(dci));
            mouse_ep = Some(HidEndpoint {
                slot_id,
                dci,
                xfer_len: m.max_packet_size.clamp(4, 64),
                ring_pa,
                report_pa,
                enq: 0,
                pcs: true,
                deq: 0,
            });
        }
    }

    if kbd_ep.is_none() && mouse_ep.is_none() {
        disable_slot(x, slot_id);
        return (false, false);
    }

    zero_page(x.hhdm, in_ctx_pa);
    write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 0, 1, add_flags);
    for dw in 0..(x.ctx_size / 4) {
        let v = read_ctx_dw(x.hhdm, dev_ctx_pa, x.ctx_size, 0, dw);
        write_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 1, dw, v);
    }
    let slot_dw0 = read_ctx_dw(x.hhdm, in_ctx_pa, x.ctx_size, 1, 0);
    let old_entries = (slot_dw0 >> 27) & 0x1F;
    let new_entries = old_entries.max(max_dci);
    write_ctx_dw(
        x.hhdm,
        in_ctx_pa,
        x.ctx_size,
        1,
        0,
        (slot_dw0 & !(0x1F << 27)) | (new_entries << 27),
    );

    if let (Some(ep), Some(k)) = (kbd_ep, kbd_if) {
        write_int_in_ep_ctx(
            x.hhdm,
            in_ctx_pa,
            x.ctx_size,
            ep.dci,
            ep.xfer_len,
            xhci_interrupt_interval(speed, k.interval),
            ep.ring_pa,
        );
    }
    if let (Some(ep), Some(m)) = (mouse_ep, mouse_if) {
        write_int_in_ep_ctx(
            x.hhdm,
            in_ctx_pa,
            x.ctx_size,
            ep.dci,
            ep.xfer_len,
            xhci_interrupt_interval(speed, m.interval),
            ep.ring_pa,
        );
    }

    x.push_cmd(
        in_ctx_pa,
        0,
        (u32::from(slot_id) << 24) | (TRB_CONFIG_EP << 10),
    );
    let Some(ev) = x.wait_event(TRB_EVT_CMD_COMP, 250) else {
        disable_slot(x, slot_id);
        return (false, false);
    };
    if ((ev.status >> 24) & 0xFF) != CC_SUCCESS {
        disable_slot(x, slot_id);
        return (false, false);
    }

    let bound_kbd = if let Some(ep) = kbd_ep {
        x.kbd = Some(ep);
        true
    } else {
        false
    };
    let bound_mouse = if let Some(ep) = mouse_ep {
        x.mouse = Some(ep);
        true
    } else {
        false
    };
    (bound_kbd, bound_mouse)
}

fn write_int_in_ep_ctx(
    hhdm: u64,
    in_ctx_pa: u64,
    ctx_size: usize,
    dci: u8,
    mps: u16,
    xhci_int: u8,
    ring_pa: u64,
) {
    let ep_idx = 1 + usize::from(dci);
    let mps32 = u32::from(mps);
    write_ctx_dw(
        hhdm,
        in_ctx_pa,
        ctx_size,
        ep_idx,
        0,
        u32::from(xhci_int) << 16,
    );
    // CErr=3 (bits 2:1), EP Type=7 Interrupt IN (bits 5:3), MaxPacketSize (bits 31:16).
    write_ctx_dw(
        hhdm,
        in_ctx_pa,
        ctx_size,
        ep_idx,
        1,
        (3 << 1) | (7 << 3) | (mps32 << 16),
    );
    write_ctx_dw(hhdm, in_ctx_pa, ctx_size, ep_idx, 2, (ring_pa as u32) | 1);
    write_ctx_dw(hhdm, in_ctx_pa, ctx_size, ep_idx, 3, (ring_pa >> 32) as u32);
    // Average TRB Length = mps (bits 15:0), Max ESIT Payload Lo = mps (bits 31:16).
    write_ctx_dw(hhdm, in_ctx_pa, ctx_size, ep_idx, 4, mps32 | (mps32 << 16));
}

/// Submit a synchronous USB Control Transfer on EP0 (Setup + optional Data + Status) and wait
/// for its Transfer Event completion.
#[allow(clippy::too_many_arguments)]
fn ep0_ctrl_xfer(
    x: &mut XhciCtrl,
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

fn disable_slot(x: &mut XhciCtrl, slot_id: u8) {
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
            if (val & (1 << 16)) != 0 {
                // SAFETY: writing `HC_OS_OWNED` requests BIOS handoff per xHCI §4.22.1.
                unsafe {
                    write_volatile((base + off) as *mut u32, val | (1 << 24));
                }
                if !wait_mmio_cond(base + off, 1 << 16, 0, 500) {
                    // SAFETY: bounded fallback clear of `HC_BIOS_OWNED`.
                    unsafe {
                        write_volatile((base + off) as *mut u32, (val & !(1 << 16)) | (1 << 24));
                    }
                }
            }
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
