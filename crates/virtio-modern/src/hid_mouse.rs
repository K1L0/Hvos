//! Pure `#![no_std]` USB HID Boot-Protocol Mouse descriptor parser and 3/4-byte boot report
//! decoder for the kernel's polling-mode xHCI driver.
//!
//! Zero `alloc`, zero hardware I/O — converts USB HID Boot-Protocol Mouse reports
//! (`[buttons, dx_i8, dy_i8_down, (wheel_i8)]`) into 3-byte PS/2 mouse packets compatible with
//! `virtio_modern::input::MouseDecoder` (delivered through `FOCUS_POLL_HID` with the AUX bit set).

use crate::hid_kbd::BootKbdInterface;

/// Button bits in byte 0 of a USB HID Boot-Protocol Mouse report (USB HID 1.11 §B.2).
pub const MOUSE_BTN_LEFT: u8 = 1 << 0;
pub const MOUSE_BTN_RIGHT: u8 = 1 << 1;
pub const MOUSE_BTN_MIDDLE: u8 = 1 << 2;

/// USB HID Boot-Protocol Mouse interface and Interrupt IN endpoint metadata extracted from a
/// USB Configuration Descriptor blob (`class=0x03`, `subclass=0x01`, `protocol=0x02`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootMouseInterface {
    /// `bConfigurationValue` from the Configuration Descriptor.
    pub config_value: u8,
    /// `bInterfaceNumber` of the HID Boot Mouse interface.
    pub interface_num: u8,
    /// Raw `bEndpointAddress` (bit 7 = 1 for IN, bits 3:0 = endpoint number 1..=15).
    pub ep_addr: u8,
    /// Endpoint number (`1..=15`).
    pub ep_num: u8,
    /// `wMaxPacketSize` from the Endpoint Descriptor.
    pub max_packet_size: u16,
    /// `bInterval` from the Endpoint Descriptor.
    pub interval: u8,
}

impl BootMouseInterface {
    /// xHCI Device Context Index (`DCI`) for this Interrupt IN endpoint (`ep_num * 2 + 1`).
    pub const fn dci(&self) -> u8 {
        self.ep_num * 2 + 1
    }
}

/// Combined HID Boot-Protocol endpoints discovered in a single USB Configuration Descriptor
/// (supports standalone keyboards, standalone mice, and composite keyboard+mouse devices).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BootHidInterfaces {
    pub kbd: Option<BootKbdInterface>,
    pub mouse: Option<BootMouseInterface>,
}

/// Parse a USB Configuration Descriptor and extract the first Boot-Protocol Keyboard
/// (`class=0x03, subclass=0x01, protocol=0x01`) and/or Boot-Protocol Mouse
/// (`class=0x03, subclass=0x01, protocol=0x02`) Interrupt IN endpoints.
pub fn parse_boot_hid_config(desc: &[u8]) -> BootHidInterfaces {
    let mut out = BootHidInterfaces::default();
    if desc.len() < 9 || desc[0] < 9 || desc[1] != 2 {
        return out;
    }
    let config_value = desc[5];
    let total_len = (u16::from_le_bytes([desc[2], desc[3]]) as usize).min(desc.len());

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ActiveIface {
        None,
        Kbd(u8),
        Mouse(u8),
    }

    let mut off = 0usize;
    let mut active = ActiveIface::None;

    while off + 2 <= total_len {
        let len = desc[off] as usize;
        let dtype = desc[off + 1];
        if len < 2 || off + len > total_len {
            break;
        }
        match dtype {
            // Interface Descriptor (bDescriptorType = 4, length >= 9)
            4 if len >= 9 => {
                let iface_num = desc[off + 2];
                let cls = desc[off + 5];
                let sub = desc[off + 6];
                let proto = desc[off + 7];
                if cls == 0x03 && sub == 0x01 && proto == 0x01 && out.kbd.is_none() {
                    active = ActiveIface::Kbd(iface_num);
                } else if cls == 0x03 && sub == 0x01 && proto == 0x02 && out.mouse.is_none() {
                    active = ActiveIface::Mouse(iface_num);
                } else {
                    active = ActiveIface::None;
                }
            }
            // Endpoint Descriptor (bDescriptorType = 5, length >= 7)
            5 if len >= 7 && active != ActiveIface::None => {
                let ep_addr = desc[off + 2];
                let bm_attr = desc[off + 3];
                let is_in = (ep_addr & 0x80) != 0;
                let ep_num = ep_addr & 0x0F;
                let is_interrupt = (bm_attr & 0x03) == 0x03;
                if is_in && is_interrupt && ep_num != 0 {
                    let max_packet_size = u16::from_le_bytes([desc[off + 4], desc[off + 5]]);
                    let interval = desc[off + 6];
                    match active {
                        ActiveIface::Kbd(interface_num) => {
                            out.kbd = Some(BootKbdInterface {
                                config_value,
                                interface_num,
                                ep_addr,
                                ep_num,
                                max_packet_size,
                                interval,
                            });
                            active = ActiveIface::None;
                        }
                        ActiveIface::Mouse(interface_num) => {
                            out.mouse = Some(BootMouseInterface {
                                config_value,
                                interface_num,
                                ep_addr,
                                ep_num,
                                max_packet_size,
                                interval,
                            });
                            active = ActiveIface::None;
                        }
                        ActiveIface::None => {}
                    }
                }
            }
            _ => {}
        }
        off += len;
    }
    out
}

/// Parse a USB Configuration Descriptor and return the first HID Boot-Protocol Mouse
/// (`class=0x03`, `subclass=0x01`, `protocol=0x02`) with an Interrupt IN endpoint.
pub fn parse_boot_mouse_config(desc: &[u8]) -> Option<BootMouseInterface> {
    parse_boot_hid_config(desc).mouse
}

/// Encode USB HID Boot Mouse displacement `(dx, usb_dy_down)` and 3-bit button mask
/// (`left=bit0, right=bit1, middle=bit2`) into a 3-byte PS/2 mouse packet `[flags, x, y]`
/// compatible with [`crate::input::MouseDecoder`].
///
/// USB HID Y grows downwards while PS/2 Y grows upwards, so `ps2_dy = -usb_dy_down`.
/// Note: `usb_dy_down = -128` maps to `ps2_dy = +128`, which fits cleanly in PS/2's 9-bit signed
/// range (`-256..=255`).
pub const fn encode_ps2_mouse(dx: i32, usb_dy_down: i32, buttons: u8) -> [u8; 3] {
    let dx_c = if dx < -256 {
        -256
    } else if dx > 255 {
        255
    } else {
        dx
    };
    let ps2_dy = -usb_dy_down;
    let dy_c = if ps2_dy < -256 {
        -256
    } else if ps2_dy > 255 {
        255
    } else {
        ps2_dy
    };
    let neg_x = if dx_c < 0 { 1u8 << 4 } else { 0 };
    let neg_y = if dy_c < 0 { 1u8 << 5 } else { 0 };
    let flags = 0x08 | (buttons & 0x07) | neg_x | neg_y;
    [flags, (dx_c as i16) as u8, (dy_c as i16) as u8]
}

/// Stateful decoder for 3-byte or 4-byte USB HID Boot-Protocol Mouse reports.
/// Suppresses idle no-op reports (`dx == 0 && dy == 0 && buttons == prev_buttons`) so
/// continuous polling does not spam `FOCUS_POLL_HID`.
#[derive(Clone, Copy, Debug, Default)]
pub struct HidMouseState {
    prev_buttons: u8,
}

impl HidMouseState {
    pub const fn new() -> Self {
        Self { prev_buttons: 0 }
    }

    pub fn reset(&mut self) {
        self.prev_buttons = 0;
    }

    /// Decode a 3-byte (or 4-byte with scroll wheel) USB HID Boot Mouse report into a 3-byte
    /// PS/2 mouse packet suitable for `FOCUS_POLL_HID` (with AUX bit 8 set on each byte).
    /// Returns `None` for truncated reports (`len < 3`) or unchanged idle reports.
    pub fn process_report(&mut self, report: &[u8]) -> Option<[u8; 3]> {
        if report.len() < 3 {
            return None;
        }
        let buttons = report[0] & 0x07;
        let dx = i32::from(report[1] as i8);
        let usb_dy_down = i32::from(report[2] as i8);
        if dx == 0 && usb_dy_down == 0 && buttons == self.prev_buttons {
            return None;
        }
        self.prev_buttons = buttons;
        Some(encode_ps2_mouse(dx, usb_dy_down, buttons))
    }
}

/// Coalescing queue for USB HID Boot-Protocol Mouse reports.
///
/// Consecutive motion reports with an unchanged button mask are accumulated into a single
/// `(dx, dy)` delta so high-rate USB mice (125–1000 Hz) deliver crisp pointer motion without
/// flooding `FOCUS_POLL_HID` or starving guest slices. Button transitions always flush prior
/// accumulated motion first and emit the click/release atomically in order, preserving exact
/// hit-test coordinates.
#[derive(Clone, Copy, Debug)]
pub struct HidMouseCoalescer {
    prev_buttons: u8,
    pkts: [[u8; 3]; 16],
    head: usize,
    len: usize,
    acc_dx: i32,
    acc_dy: i32,
    acc_buttons: u8,
    has_acc: bool,
    out_pkt: [u8; 3],
    out_idx: u8,
}

impl Default for HidMouseCoalescer {
    fn default() -> Self {
        Self::new()
    }
}

impl HidMouseCoalescer {
    pub const fn new() -> Self {
        Self {
            prev_buttons: 0,
            pkts: [[0; 3]; 16],
            head: 0,
            len: 0,
            acc_dx: 0,
            acc_dy: 0,
            acc_buttons: 0,
            has_acc: false,
            out_pkt: [0; 3],
            out_idx: 3,
        }
    }

    /// Clear all queued packets and pending accumulated motion (preserving button state if
    /// needed is avoided on focus switches so stale clicks cannot leak).
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
        self.acc_dx = 0;
        self.acc_dy = 0;
        self.has_acc = false;
        self.out_idx = 3;
    }

    /// True while a 3-byte PS/2 packet is partway through being drained by `FOCUS_POLL_HID`.
    #[inline]
    pub const fn in_progress(&self) -> bool {
        self.out_idx < 3
    }

    fn enqueue_pkt(&mut self, pkt: [u8; 3]) {
        if self.len < self.pkts.len() {
            let tail = (self.head + self.len) % self.pkts.len();
            self.pkts[tail] = pkt;
            self.len += 1;
        }
    }

    fn dequeue_pkt(&mut self) -> Option<[u8; 3]> {
        if self.len == 0 {
            return None;
        }
        let pkt = self.pkts[self.head];
        self.head = (self.head + 1) % self.pkts.len();
        self.len -= 1;
        Some(pkt)
    }

    /// Pop one chunk (`dx in -256..=255`, `usb_dy in -255..=256` -> `ps2_dy in -256..=255`)
    /// from the accumulated same-button delta.
    fn take_acc_chunk(&mut self) -> Option<[u8; 3]> {
        if !self.has_acc {
            return None;
        }
        if self.acc_dx == 0 && self.acc_dy == 0 {
            self.has_acc = false;
            return None;
        }
        let step_x = self.acc_dx.clamp(-256, 255);
        let step_y = self.acc_dy.clamp(-255, 256);
        self.acc_dx -= step_x;
        self.acc_dy -= step_y;
        if self.acc_dx == 0 && self.acc_dy == 0 {
            self.has_acc = false;
        }
        Some(encode_ps2_mouse(step_x, step_y, self.acc_buttons))
    }

    fn flush_acc_to_queue(&mut self) {
        while let Some(pkt) = self.take_acc_chunk() {
            if self.len == self.pkts.len() {
                break;
            }
            self.enqueue_pkt(pkt);
        }
    }

    /// Ingest a raw 3-byte or 4-byte USB HID Boot Mouse report.
    pub fn push_report(&mut self, report: &[u8]) {
        if report.len() < 3 {
            return;
        }
        let buttons = report[0] & 0x07;
        let dx = i32::from(report[1] as i8);
        let usb_dy_down = i32::from(report[2] as i8);

        if buttons != self.prev_buttons {
            // Flush prior motion at the old button state before emitting the button edge.
            self.flush_acc_to_queue();
            self.prev_buttons = buttons;
            self.enqueue_pkt(encode_ps2_mouse(dx, usb_dy_down, buttons));
            return;
        }

        if dx == 0 && usb_dy_down == 0 {
            return;
        }
        self.acc_dx = self.acc_dx.saturating_add(dx);
        self.acc_dy = self.acc_dy.saturating_add(usb_dy_down);
        self.acc_buttons = buttons;
        self.has_acc = true;
    }

    /// Pop the next PS/2 mouse byte for `FOCUS_POLL_HID` (emits complete 3-byte packets).
    pub fn pop_byte(&mut self) -> Option<u8> {
        if self.out_idx < 3 {
            let b = self.out_pkt[self.out_idx as usize];
            self.out_idx += 1;
            return Some(b);
        }
        let next = self.dequeue_pkt().or_else(|| self.take_acc_chunk())?;
        self.out_pkt = next;
        self.out_idx = 1;
        Some(next[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Cursor, MouseDecoder, MousePacket};

    #[test]
    fn parse_standalone_mouse_and_composite_hid_descriptors() {
        // Standalone QEMU `usb-mouse` 34-byte Configuration Descriptor (protocol=0x02, EP1 IN).
        let mouse_desc: [u8; 34] = [
            9, 2, 34, 0, 1, 1, 0, 0xA0, 50, // Config
            9, 4, 0, 0, 1, 0x03, 0x01, 0x02, 0, // Interface 0: Boot Mouse
            9, 0x21, 0x11, 0x01, 0, 1, 0x22, 52, 0, // HID
            7, 5, 0x81, 0x03, 4, 0, 10, // EP1 IN Interrupt MPS=4 Interval=10ms
        ];
        let m = parse_boot_mouse_config(&mouse_desc).expect("boot mouse");
        assert_eq!(m.config_value, 1);
        assert_eq!(m.interface_num, 0);
        assert_eq!(m.ep_addr, 0x81);
        assert_eq!(m.ep_num, 1);
        assert_eq!(m.dci(), 3);
        assert_eq!(m.max_packet_size, 4);
        assert_eq!(m.interval, 10);

        let single = parse_boot_hid_config(&mouse_desc);
        assert_eq!(single.kbd, None);
        assert_eq!(single.mouse, Some(m));

        // Composite USB HID device: Interface 0 = Boot Keyboard (EP1 IN),
        // Interface 1 = Boot Mouse (EP2 IN).
        let composite: [u8; 59] = [
            9, 2, 59, 0, 2, 1, 0, 0xA0, 50, // Config (2 interfaces)
            9, 4, 0, 0, 1, 0x03, 0x01, 0x01, 0, // Interface 0: Boot Kbd
            9, 0x21, 0x11, 0x01, 0, 1, 0x22, 63, 0, // HID
            7, 5, 0x81, 0x03, 8, 0, 8, // EP1 IN (DCI 3)
            9, 4, 1, 0, 1, 0x03, 0x01, 0x02, 0, // Interface 1: Boot Mouse
            9, 0x21, 0x11, 0x01, 0, 1, 0x22, 52, 0, // HID
            7, 5, 0x82, 0x03, 4, 0, 4, // EP2 IN (DCI 5)
        ];
        let both = parse_boot_hid_config(&composite);
        let kbd = both.kbd.expect("composite kbd");
        let mouse = both.mouse.expect("composite mouse");
        assert_eq!(kbd.interface_num, 0);
        assert_eq!(kbd.dci(), 3);
        assert_eq!(mouse.interface_num, 1);
        assert_eq!(mouse.ep_addr, 0x82);
        assert_eq!(mouse.dci(), 5);
    }

    #[test]
    fn boot_mouse_3_and_4_byte_reports_round_trip_through_ps2_decoder_and_cursor() {
        let mut st = HidMouseState::new();
        let mut dec = MouseDecoder::new();
        let mut cur = Cursor::centered_in(1280, 720);
        assert_eq!((cur.x, cur.y), (640, 360));

        // Truncated report (< 3 bytes) and initial idle report produce nothing.
        assert_eq!(st.process_report(&[0, 1]), None);
        assert_eq!(st.process_report(&[0, 0, 0]), None);

        // Move right +12, down +20 with Left button pressed (3-byte report).
        let pkt = st.process_report(&[MOUSE_BTN_LEFT, 12, 20]).unwrap();
        let mut decoded = None;
        for b in pkt {
            decoded = dec.feed(b);
        }
        let p = decoded.expect("3-byte PS/2 packet");
        assert_eq!(
            p,
            MousePacket {
                dx: 12,
                dy: -20, // PS/2 +Y is up, so USB +20 down becomes -20
                left: true,
                right: false,
                middle: false,
            }
        );
        cur.apply_in(&p, 1280, 720);
        assert_eq!((cur.x, cur.y), (652, 380));

        // Holding Left button with zero motion is suppressed as idle.
        assert_eq!(st.process_report(&[MOUSE_BTN_LEFT, 0, 0, 0]), None);

        // Release Left button + press Right & Middle with zero motion (4-byte report with wheel).
        let pkt2 = st
            .process_report(&[MOUSE_BTN_RIGHT | MOUSE_BTN_MIDDLE, 0, 0, 1])
            .unwrap();
        let mut p2 = None;
        for b in pkt2 {
            p2 = dec.feed(b);
        }
        assert_eq!(
            p2.unwrap(),
            MousePacket {
                dx: 0,
                dy: 0,
                left: false,
                right: true,
                middle: true,
            }
        );

        // Extreme negative & positive i8 displacements: dx = -128, usb_dy = -128 (up 128).
        let pkt3 = st.process_report(&[0, 0x80, 0x80, 0xFF]).unwrap();
        let mut p3 = None;
        for b in pkt3 {
            p3 = dec.feed(b);
        }
        let p3 = p3.unwrap();
        assert_eq!(p3.dx, -128);
        assert_eq!(p3.dy, 128);
        cur.apply_in(&p3, 1280, 720);
        assert_eq!((cur.x, cur.y), (652 - 128, 380 - 128));

        // Extreme positive i8 displacements: dx = +127, usb_dy = +127 (down 127).
        let pkt4 = st.process_report(&[0, 0x7F, 0x7F]).unwrap();
        let mut p4 = None;
        for b in pkt4 {
            p4 = dec.feed(b);
        }
        let p4 = p4.unwrap();
        assert_eq!(p4.dx, 127);
        assert_eq!(p4.dy, -127);
    }

    #[test]
    fn mouse_coalescer_merges_motion_preserves_clicks_and_splits_large_deltas() {
        let mut coal = HidMouseCoalescer::new();
        let mut dec = MouseDecoder::new();

        let drain_packets = |c: &mut HidMouseCoalescer, d: &mut MouseDecoder| {
            let mut out = alloc::vec::Vec::new();
            while let Some(b) = c.pop_byte() {
                if let Some(p) = d.feed(b) {
                    out.push(p);
                }
            }
            assert!(!c.in_progress());
            out
        };

        // 10 consecutive same-button motion reports coalesce into ONE PS/2 packet.
        for _ in 0..10 {
            coal.push_report(&[0, 3, 2]);
        }
        let pkts = drain_packets(&mut coal, &mut dec);
        assert_eq!(pkts.len(), 1);
        assert_eq!(
            pkts[0],
            MousePacket {
                dx: 30,
                dy: -20,
                left: false,
                right: false,
                middle: false,
            }
        );

        // Motion followed by click press + drag motion + release preserves exact ordering.
        coal.push_report(&[0, 10, 5]);
        coal.push_report(&[0, 5, 5]);
        coal.push_report(&[MOUSE_BTN_LEFT, 0, 0]);
        coal.push_report(&[MOUSE_BTN_LEFT, 4, 2]);
        coal.push_report(&[MOUSE_BTN_LEFT, 6, 3]);
        coal.push_report(&[0, 0, 0]);
        let pkts = drain_packets(&mut coal, &mut dec);
        assert_eq!(
            pkts,
            alloc::vec![
                MousePacket {
                    dx: 15,
                    dy: -10,
                    left: false,
                    right: false,
                    middle: false
                },
                MousePacket {
                    dx: 0,
                    dy: 0,
                    left: true,
                    right: false,
                    middle: false
                },
                MousePacket {
                    dx: 10,
                    dy: -5,
                    left: true,
                    right: false,
                    middle: false
                },
                MousePacket {
                    dx: 0,
                    dy: 0,
                    left: false,
                    right: false,
                    middle: false
                },
            ]
        );

        // Large accumulated motion (>255) splits cleanly across PS/2 9-bit packets without loss.
        for _ in 0..4 {
            coal.push_report(&[0, 100, (-100i8) as u8]);
        }
        let pkts = drain_packets(&mut coal, &mut dec);
        assert_eq!(pkts.len(), 2);
        let total_dx: i32 = pkts.iter().map(|p| p.dx).sum();
        let total_dy: i32 = pkts.iter().map(|p| p.dy).sum();
        assert_eq!(total_dx, 400);
        assert_eq!(total_dy, 400); // USB -400 up -> PS/2 +400 up

        // Cancelling same-button jitter emits zero packets.
        coal.push_report(&[0, 7, (-3i8) as u8]);
        coal.push_report(&[0, (-7i8) as u8, 3]);
        assert_eq!(coal.pop_byte(), None);
    }
}
