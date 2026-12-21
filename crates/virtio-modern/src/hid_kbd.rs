//! Pure `#![no_std]` USB HID Boot-Protocol Keyboard report differ, scancode/ASCII translator,
//! and USB Configuration Descriptor parser for the kernel's polling-mode xHCI driver.
//!
//! Zero `alloc`, zero hardware I/O — fully unit-tested on the host.

/// USB HID Boot-Protocol Keyboard interface and Interrupt IN endpoint metadata extracted from
/// a USB Configuration Descriptor blob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootKbdInterface {
    /// `bConfigurationValue` from the Configuration Descriptor.
    pub config_value: u8,
    /// `bInterfaceNumber` of the HID Boot Keyboard interface.
    pub interface_num: u8,
    /// Raw `bEndpointAddress` (bit 7 = 1 for IN, bits 3:0 = endpoint number 1..=15).
    pub ep_addr: u8,
    /// Endpoint number (`1..=15`).
    pub ep_num: u8,
    /// `wMaxPacketSize` (clamped by caller when programming xHCI).
    pub max_packet_size: u16,
    /// `bInterval` from the Endpoint Descriptor.
    pub interval: u8,
}

impl BootKbdInterface {
    /// xHCI Device Context Index (`DCI`) for this Interrupt IN endpoint (`ep_num * 2 + 1`).
    pub const fn dci(&self) -> u8 {
        self.ep_num * 2 + 1
    }
}

/// Parse a USB Configuration Descriptor (including concatenated Interface/HID/Endpoint
/// descriptors) and return the first HID Boot-Protocol Keyboard (`class=0x03`, `subclass=0x01`,
/// `protocol=0x01`) with an Interrupt IN endpoint.
pub fn parse_boot_kbd_config(desc: &[u8]) -> Option<BootKbdInterface> {
    if desc.len() < 9 || desc[0] < 9 || desc[1] != 2 {
        return None;
    }
    let config_value = desc[5];
    let total_len = (u16::from_le_bytes([desc[2], desc[3]]) as usize).min(desc.len());

    let mut off = 0usize;
    let mut in_boot_kbd_iface = false;
    let mut iface_num = 0u8;

    while off + 2 <= total_len {
        let len = desc[off] as usize;
        let dtype = desc[off + 1];
        if len < 2 || off + len > total_len {
            break;
        }
        match dtype {
            // Interface Descriptor (bDescriptorType = 4, length >= 9)
            4 if len >= 9 => {
                let cls = desc[off + 5];
                let sub = desc[off + 6];
                let proto = desc[off + 7];
                if cls == 0x03 && sub == 0x01 && proto == 0x01 {
                    in_boot_kbd_iface = true;
                    iface_num = desc[off + 2];
                } else {
                    in_boot_kbd_iface = false;
                }
            }
            // Endpoint Descriptor (bDescriptorType = 5, length >= 7)
            5 if in_boot_kbd_iface && len >= 7 => {
                let ep_addr = desc[off + 2];
                let bm_attr = desc[off + 3];
                let is_in = (ep_addr & 0x80) != 0;
                let ep_num = ep_addr & 0x0F;
                let is_interrupt = (bm_attr & 0x03) == 0x03;
                if is_in && is_interrupt && ep_num != 0 {
                    let max_packet_size = u16::from_le_bytes([desc[off + 4], desc[off + 5]]);
                    let interval = desc[off + 6];
                    return Some(BootKbdInterface {
                        config_value,
                        interface_num: iface_num,
                        ep_addr,
                        ep_num,
                        max_packet_size,
                        interval,
                    });
                }
            }
            _ => {}
        }
        off += len;
    }
    None
}

/// Convert a USB `bInterval` and xHCI port speed (`1`=FS, `2`=LS, `3`=HS, `4`=SS) into the
/// xHCI Endpoint Context `Interval` field (`2^Interval * 125us`, `0..=15`).
pub const fn xhci_interrupt_interval(speed: u8, b_interval: u8) -> u8 {
    match speed {
        // Low/Full Speed: bInterval is in 1ms frames (1..=255). Convert to 125us microframes.
        1 | 2 => {
            let ms = if b_interval == 0 { 10 } else { b_interval } as u32;
            let uframes = ms * 8;
            // floor(log2(uframes)), clamped to 3..=10 (1ms..128ms).
            let mut exp = 0u8;
            let mut v = uframes;
            while v > 1 {
                v >>= 1;
                exp += 1;
            }
            if exp < 3 {
                3
            } else if exp > 10 {
                10
            } else {
                exp
            }
        }
        // High/Super Speed: bInterval is 1..=16 representing 2^(bInterval-1) microframes.
        _ => {
            let v = b_interval.saturating_sub(1);
            if v > 15 { 15 } else { v }
        }
    }
}

/// Modifier bit positions in byte 0 of a USB HID Boot-Protocol Keyboard report.
pub const MOD_LCTRL: u8 = 1 << 0;
pub const MOD_LSHIFT: u8 = 1 << 1;
pub const MOD_LALT: u8 = 1 << 2;
pub const MOD_LGUI: u8 = 1 << 3;
pub const MOD_RCTRL: u8 = 1 << 4;
pub const MOD_RSHIFT: u8 = 1 << 5;
pub const MOD_RALT: u8 = 1 << 6;
pub const MOD_RGUI: u8 = 1 << 7;

/// One key transition emitted when diffing two 8-byte HID boot keyboard reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidKeyTransition {
    /// USB HID Keyboard/Keypad Usage ID (`0x04..=0x65`, or `0xE0..=0xE7` for modifiers).
    pub usage: u8,
    /// `true` = make (press), `false` = break (release).
    pub down: bool,
    /// Active modifier bitmask at the time of this transition.
    pub mods: u8,
}

/// Fixed-capacity output of [`HidKbdState::process_report`] (max 8 modifiers + 6 releases + 6 presses = 20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidDiff {
    pub events: [HidKeyTransition; 20],
    pub len: usize,
}

impl HidDiff {
    pub const fn empty() -> Self {
        Self {
            events: [HidKeyTransition {
                usage: 0,
                down: false,
                mods: 0,
            }; 20],
            len: 0,
        }
    }

    pub fn slice(&self) -> &[HidKeyTransition] {
        &self.events[..self.len]
    }

    fn push(&mut self, ev: HidKeyTransition) {
        if self.len < self.events.len() {
            self.events[self.len] = ev;
            self.len += 1;
        }
    }
}

/// Stateful differ for 8-byte USB HID Boot-Protocol Keyboard reports (`[mods, reserved, k0..k5]`).
#[derive(Clone, Copy, Debug, Default)]
pub struct HidKbdState {
    prev_mods: u8,
    prev_keys: [u8; 6],
}

impl HidKbdState {
    pub const fn new() -> Self {
        Self {
            prev_mods: 0,
            prev_keys: [0; 6],
        }
    }

    /// Reset tracked key state (e.g., on controller re-init).
    pub fn reset(&mut self) {
        self.prev_mods = 0;
        self.prev_keys = [0; 6];
    }

    /// Diff `report` against the previous 8-byte boot report and return ordered make/break events:
    ///   1. Released non-modifier keys (breaks),
    ///   2. Released modifiers (breaks),
    ///   3. Pressed modifiers (makes),
    ///   4. Pressed non-modifier keys (makes).
    ///
    /// Ordering ensures modifiers are active before key makes and held through key breaks.
    /// Reports containing `0x01` (`ErrorRollOver`) in `report[2..8]` are ignored per USB HID §B.1.
    pub fn process_report(&mut self, report: [u8; 8]) -> HidDiff {
        let mut diff = HidDiff::empty();
        let mods = report[0];
        let keys = [
            report[2], report[3], report[4], report[5], report[6], report[7],
        ];

        // USB HID spec §B.1: 0x01 in any key slot signals phantom/rollover state; ignore report.
        for &k in &keys {
            if k == 0x01 {
                return diff;
            }
        }

        // 1. Key breaks (present in prev_keys, absent in new keys).
        for &pk in &self.prev_keys {
            if pk >= 0x04 && !contains_key(&keys, pk) {
                diff.push(HidKeyTransition {
                    usage: pk,
                    down: false,
                    mods: self.prev_mods,
                });
            }
        }

        // 2. Modifier breaks.
        let mut cur_mods = self.prev_mods;
        for bit in 0..8u8 {
            let mask = 1u8 << bit;
            if (self.prev_mods & mask) != 0 && (mods & mask) == 0 {
                cur_mods &= !mask;
                diff.push(HidKeyTransition {
                    usage: 0xE0 + bit,
                    down: false,
                    mods: cur_mods,
                });
            }
        }

        // 3. Modifier makes.
        for bit in 0..8u8 {
            let mask = 1u8 << bit;
            if (self.prev_mods & mask) == 0 && (mods & mask) != 0 {
                cur_mods |= mask;
                diff.push(HidKeyTransition {
                    usage: 0xE0 + bit,
                    down: true,
                    mods: cur_mods,
                });
            }
        }

        // 4. Key makes (present in new keys, absent in prev_keys).
        for (i, &k) in keys.iter().enumerate() {
            // Skip reserved codes (< 0x04) and duplicate entries within the same report.
            if k < 0x04 || contains_key(&keys[..i], k) {
                continue;
            }
            if !contains_key(&self.prev_keys, k) {
                diff.push(HidKeyTransition {
                    usage: k,
                    down: true,
                    mods,
                });
            }
        }

        self.prev_mods = mods;
        self.prev_keys = keys;
        diff
    }
}

fn contains_key(arr: &[u8], key: u8) -> bool {
    let mut i = 0;
    while i < arr.len() {
        if arr[i] == key {
            return true;
        }
        i += 1;
    }
    false
}

/// Translate a USB HID Keyboard Usage ID (`0x04..=0x52`, `0xE0..=0xE7`) into a PS/2 Set-1 make
/// code `(is_extended_e0, make_code)` compatible with `virtio_modern::input::Set1Decoder`.
pub const fn usage_to_set1(usage: u8) -> Option<(bool, u8)> {
    match usage {
        // Letters a..z (USB HID 0x04..=0x1D)
        0x04 => Some((false, 0x1E)), // a
        0x05 => Some((false, 0x30)), // b
        0x06 => Some((false, 0x2E)), // c
        0x07 => Some((false, 0x20)), // d
        0x08 => Some((false, 0x12)), // e
        0x09 => Some((false, 0x21)), // f
        0x0A => Some((false, 0x22)), // g
        0x0B => Some((false, 0x23)), // h
        0x0C => Some((false, 0x17)), // i
        0x0D => Some((false, 0x24)), // j
        0x0E => Some((false, 0x25)), // k
        0x0F => Some((false, 0x26)), // l
        0x10 => Some((false, 0x32)), // m
        0x11 => Some((false, 0x31)), // n
        0x12 => Some((false, 0x18)), // o
        0x13 => Some((false, 0x19)), // p
        0x14 => Some((false, 0x10)), // q
        0x15 => Some((false, 0x13)), // r
        0x16 => Some((false, 0x1F)), // s
        0x17 => Some((false, 0x14)), // t
        0x18 => Some((false, 0x16)), // u
        0x19 => Some((false, 0x2F)), // v
        0x1A => Some((false, 0x11)), // w
        0x1B => Some((false, 0x2D)), // x
        0x1C => Some((false, 0x15)), // y
        0x1D => Some((false, 0x2C)), // z
        // Digits 1..9, 0 (USB HID 0x1E..=0x27)
        0x1E..=0x27 => Some((false, 0x02 + (usage - 0x1E))),
        // Enter, Esc, Backspace, Tab, Space
        0x28 => Some((false, 0x1C)), // Enter
        0x29 => Some((false, 0x01)), // Esc
        0x2A => Some((false, 0x0E)), // Backspace
        0x2B => Some((false, 0x0F)), // Tab
        0x2C => Some((false, 0x39)), // Space
        // Punctuation (USB HID 0x2D..=0x38)
        0x2D => Some((false, 0x0C)), // - _
        0x2E => Some((false, 0x0D)), // = +
        0x2F => Some((false, 0x1A)), // [ {
        0x30 => Some((false, 0x1B)), // ] }
        0x31 => Some((false, 0x2B)), // \ |
        0x32 => Some((false, 0x2B)), // Non-US # ~
        0x33 => Some((false, 0x27)), // ; :
        0x34 => Some((false, 0x28)), // ' "
        0x35 => Some((false, 0x29)), // ` ~
        0x36 => Some((false, 0x33)), // , <
        0x37 => Some((false, 0x34)), // . >
        0x38 => Some((false, 0x35)), // / ?
        0x39 => Some((false, 0x3A)), // CapsLock
        // Function keys F1..F12 (USB HID 0x3A..=0x45)
        0x3A..=0x43 => Some((false, 0x3B + (usage - 0x3A))),
        0x44 => Some((false, 0x57)), // F11
        0x45 => Some((false, 0x58)), // F12
        // Navigation & Arrow keys (extended 0xE0 prefix)
        0x49 => Some((true, 0x52)), // Insert
        0x4A => Some((true, 0x47)), // Home
        0x4B => Some((true, 0x49)), // PageUp
        0x4C => Some((true, 0x53)), // Delete
        0x4D => Some((true, 0x4F)), // End
        0x4E => Some((true, 0x51)), // PageDown
        0x4F => Some((true, 0x4D)), // Right Arrow
        0x50 => Some((true, 0x4B)), // Left Arrow
        0x51 => Some((true, 0x50)), // Down Arrow
        0x52 => Some((true, 0x48)), // Up Arrow
        // Modifier keys (0xE0..=0xE7)
        0xE0 => Some((false, 0x1D)), // Left Ctrl
        0xE1 => Some((false, 0x2A)), // Left Shift
        0xE2 => Some((false, 0x38)), // Left Alt
        0xE3 => Some((true, 0x5B)),  // Left Meta/GUI
        0xE4 => Some((true, 0x1D)),  // Right Ctrl
        0xE5 => Some((false, 0x36)), // Right Shift
        0xE6 => Some((true, 0x38)),  // Right Alt
        0xE7 => Some((true, 0x5C)),  // Right Meta/GUI
        _ => None,
    }
}

/// Encode a [`HidKeyTransition`] into 1 or 2 PS/2 Set-1 scancode bytes (written into `out`,
/// returning the byte count `0..=2`).
pub fn encode_set1(ev: HidKeyTransition, out: &mut [u8; 2]) -> usize {
    let Some((ext, make)) = usage_to_set1(ev.usage) else {
        return 0;
    };
    let byte = if ev.down { make } else { make | 0x80 };
    if ext {
        out[0] = 0xE0;
        out[1] = byte;
        2
    } else {
        out[0] = byte;
        1
    }
}

/// Translate a pressed USB HID Keyboard Usage ID + modifier mask into a single ASCII byte for
/// `Hc::ConsoleRead` (`dom0>`). Returns `None` for non-ASCII keys (modifiers, function keys, etc.).
pub const fn usage_to_ascii(usage: u8, mods: u8) -> Option<u8> {
    let shift = (mods & (MOD_LSHIFT | MOD_RSHIFT)) != 0;
    let ctrl = (mods & (MOD_LCTRL | MOD_RCTRL)) != 0;

    if usage >= 0x04 && usage <= 0x1D {
        let idx = usage - 0x04;
        if ctrl {
            return Some(1 + idx); // Ctrl+A = 0x01 .. Ctrl+Z = 0x1A
        }
        return Some(if shift { b'A' + idx } else { b'a' + idx });
    }

    match usage {
        0x1E => Some(if shift { b'!' } else { b'1' }),
        0x1F => Some(if shift { b'@' } else { b'2' }),
        0x20 => Some(if shift { b'#' } else { b'3' }),
        0x21 => Some(if shift { b'$' } else { b'4' }),
        0x22 => Some(if shift { b'%' } else { b'5' }),
        0x23 => Some(if shift { b'^' } else { b'6' }),
        0x24 => Some(if shift { b'&' } else { b'7' }),
        0x25 => Some(if shift { b'*' } else { b'8' }),
        0x26 => Some(if shift { b'(' } else { b'9' }),
        0x27 => Some(if shift { b')' } else { b'0' }),
        0x28 => Some(b'\r'),
        0x29 => Some(0x1B), // Esc
        0x2A => Some(0x08), // Backspace
        0x2B => Some(b'\t'),
        0x2C => Some(b' '),
        0x2D => Some(if shift { b'_' } else { b'-' }),
        0x2E => Some(if shift { b'+' } else { b'=' }),
        0x2F => Some(if shift { b'{' } else { b'[' }),
        0x30 => Some(if shift { b'}' } else { b']' }),
        0x31 | 0x32 => Some(if shift { b'|' } else { b'\\' }),
        0x33 => Some(if shift { b':' } else { b';' }),
        0x34 => Some(if shift { b'"' } else { b'\'' }),
        0x35 => Some(if shift { b'~' } else { b'`' }),
        0x36 => Some(if shift { b'<' } else { b',' }),
        0x37 => Some(if shift { b'>' } else { b'.' }),
        0x38 => Some(if shift { b'?' } else { b'/' }),
        _ => None,
    }
}

/// Encode a pressed USB HID key into console input bytes (1 ASCII byte, or 3-byte VT100 CSI
/// arrow sequence `\x1b[A`..`\x1b[D` for Up/Down/Right/Left). Returns `0` for releases or
/// non-printable keys.
pub fn encode_console_bytes(ev: HidKeyTransition, out: &mut [u8; 4]) -> usize {
    if !ev.down {
        return 0;
    }
    if let Some(b) = usage_to_ascii(ev.usage, ev.mods) {
        out[0] = b;
        return 1;
    }
    let arrow = match ev.usage {
        0x52 => b'A', // Up
        0x51 => b'B', // Down
        0x4F => b'C', // Right
        0x50 => b'D', // Left
        _ => return 0,
    };
    out[0] = 0x1B;
    out[1] = b'[';
    out[2] = arrow;
    3
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Hotkeys, KeyAction, Set1Decoder};

    #[test]
    fn hid_boot_report_diffing_and_modifiers() {
        let mut st = HidKbdState::new();

        // Press Shift + 'h' simultaneously -> LShift make comes before 'h' make.
        let d1 = st.process_report([MOD_LSHIFT, 0, 0x0B, 0, 0, 0, 0, 0]);
        assert_eq!(d1.len, 2);
        assert_eq!(
            d1.slice()[0],
            HidKeyTransition {
                usage: 0xE1,
                down: true,
                mods: MOD_LSHIFT,
            }
        );
        assert_eq!(
            d1.slice()[1],
            HidKeyTransition {
                usage: 0x0B,
                down: true,
                mods: MOD_LSHIFT,
            }
        );

        // Hold Shift + 'h', also press 'i' -> only 'i' make emitted.
        let d2 = st.process_report([MOD_LSHIFT, 0, 0x0B, 0x0C, 0, 0, 0, 0]);
        assert_eq!(d2.len, 1);
        assert_eq!(
            d2.slice()[0],
            HidKeyTransition {
                usage: 0x0C,
                down: true,
                mods: MOD_LSHIFT,
            }
        );

        // Rollover error report (0x01) is silently ignored without corrupting tracked state.
        let d_err = st.process_report([0, 0, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01]);
        assert_eq!(d_err.len, 0);

        // Release all -> 'h' break, 'i' break, then LShift break.
        let d3 = st.process_report([0; 8]);
        assert_eq!(d3.len, 3);
        assert_eq!(d3.slice()[0].usage, 0x0B);
        assert!(!d3.slice()[0].down);
        assert_eq!(d3.slice()[1].usage, 0x0C);
        assert!(!d3.slice()[1].down);
        assert_eq!(d3.slice()[2].usage, 0xE1);
        assert!(!d3.slice()[2].down);
    }

    #[test]
    fn hid_usage_to_ascii_and_console_bytes() {
        assert_eq!(usage_to_ascii(0x04, 0), Some(b'a'));
        assert_eq!(usage_to_ascii(0x04, MOD_LSHIFT), Some(b'A'));
        assert_eq!(usage_to_ascii(0x1D, MOD_RSHIFT), Some(b'Z'));
        assert_eq!(usage_to_ascii(0x06, MOD_LCTRL), Some(0x03)); // Ctrl+C
        assert_eq!(usage_to_ascii(0x1E, 0), Some(b'1'));
        assert_eq!(usage_to_ascii(0x1E, MOD_LSHIFT), Some(b'!'));
        assert_eq!(usage_to_ascii(0x27, MOD_LSHIFT), Some(b')'));
        assert_eq!(usage_to_ascii(0x28, 0), Some(b'\r'));
        assert_eq!(usage_to_ascii(0x2A, 0), Some(0x08));
        assert_eq!(usage_to_ascii(0x2D, 0), Some(b'-'));
        assert_eq!(usage_to_ascii(0x2D, MOD_LSHIFT), Some(b'_'));
        assert_eq!(usage_to_ascii(0x38, MOD_LSHIFT), Some(b'?'));
        assert_eq!(usage_to_ascii(0xE1, MOD_LSHIFT), None);

        // Arrow keys emit VT100 CSI sequences on make, nothing on break.
        let mut buf = [0u8; 4];
        let n = encode_console_bytes(
            HidKeyTransition {
                usage: 0x52,
                down: true,
                mods: 0,
            },
            &mut buf,
        );
        assert_eq!(&buf[..n], b"\x1b[A");
        assert_eq!(
            encode_console_bytes(
                HidKeyTransition {
                    usage: 0x52,
                    down: false,
                    mods: 0,
                },
                &mut buf,
            ),
            0
        );
    }

    #[test]
    fn hid_set1_round_trip_through_decoder_and_hotkeys() {
        let mut st = HidKbdState::new();
        let mut dec = Set1Decoder::new();
        let mut hk = Hotkeys::new();

        // Press Ctrl+Shift+C via USB HID boot report -> Set-1 -> Hotkeys::ClipCopy.
        let d = st.process_report([MOD_LCTRL | MOD_LSHIFT, 0, 0x06, 0, 0, 0, 0, 0]);
        let mut saw_clip_copy = false;
        for &ev in d.slice() {
            let mut s1 = [0u8; 2];
            let n = encode_set1(ev, &mut s1);
            assert!(n >= 1);
            for &b in &s1[..n] {
                if let Some(kev) = dec.feed(b) {
                    if hk.on_key(kev) == KeyAction::ClipCopy {
                        saw_clip_copy = true;
                    }
                }
            }
        }
        assert!(saw_clip_copy);

        // Extended Up arrow (0x52) -> 0xE0 0x48 -> Linux KEY_UP (103).
        let mut s1 = [0u8; 2];
        let n = encode_set1(
            HidKeyTransition {
                usage: 0x52,
                down: true,
                mods: 0,
            },
            &mut s1,
        );
        assert_eq!(&s1[..n], &[0xE0, 0x48]);
        assert_eq!(dec.feed(s1[0]), None);
        let kev = dec.feed(s1[1]).unwrap();
        assert_eq!(kev.code, 103);
        assert!(kev.down);
    }

    #[test]
    fn parse_usb_boot_keyboard_config_descriptor() {
        // Standard 34-byte USB Configuration Descriptor (Config 9B + Interface 9B + HID 9B + EP 7B)
        // matching QEMU `usb-kbd`.
        let desc: [u8; 34] = [
            // Configuration Descriptor
            9, 2, 34, 0, 1, 1, 0, 0xA0, 50,
            // Interface Descriptor: iface 0, class 0x03 (HID), subclass 0x01 (Boot), proto 0x01 (Kbd)
            9, 4, 0, 0, 1, 0x03, 0x01, 0x01, 0, // HID Descriptor
            9, 0x21, 0x11, 0x01, 0, 1, 0x22, 63, 0,
            // Endpoint Descriptor: EP1 IN (0x81), Interrupt (0x03), MPS=8, bInterval=10ms
            7, 5, 0x81, 0x03, 8, 0, 10,
        ];
        let kbd = parse_boot_kbd_config(&desc).expect("boot keyboard descriptor");
        assert_eq!(kbd.config_value, 1);
        assert_eq!(kbd.interface_num, 0);
        assert_eq!(kbd.ep_addr, 0x81);
        assert_eq!(kbd.ep_num, 1);
        assert_eq!(kbd.dci(), 3);
        assert_eq!(kbd.max_packet_size, 8);
        assert_eq!(kbd.interval, 10);
        assert_eq!(xhci_interrupt_interval(1, 10), 6); // 10ms -> 80 uframes -> 2^6=64 (8ms)
        assert_eq!(xhci_interrupt_interval(3, 4), 3);

        // Non-keyboard HID mouse (protocol 0x02) must be rejected.
        let mut mouse_desc = desc;
        mouse_desc[16] = 0x02;
        assert_eq!(parse_boot_kbd_config(&mouse_desc), None);
    }

    #[test]
    fn hid_hotkey_chords_ctrl_shift_q_e_and_ctrl_alt_q() {
        let feed_report = |st: &mut HidKbdState,
                           dec: &mut Set1Decoder,
                           hk: &mut Hotkeys,
                           rep: [u8; 8]|
         -> alloc::vec::Vec<KeyAction> {
            let mut acts = alloc::vec::Vec::new();
            let d = st.process_report(rep);
            for &ev in d.slice() {
                let mut s1 = [0u8; 2];
                let n = encode_set1(ev, &mut s1);
                for &b in &s1[..n] {
                    if let Some(kev) = dec.feed(b) {
                        acts.push(hk.on_key(kev));
                    }
                }
            }
            acts
        };

        let mut st = HidKbdState::new();
        let mut dec = Set1Decoder::new();
        let mut hk = Hotkeys::new();

        // Sequential LCtrl -> LShift -> Q -> release all: QuitDesktop + Q break swallowed.
        let _ = feed_report(&mut st, &mut dec, &mut hk, [MOD_LCTRL, 0, 0, 0, 0, 0, 0, 0]);
        let _ = feed_report(
            &mut st,
            &mut dec,
            &mut hk,
            [MOD_LCTRL | MOD_LSHIFT, 0, 0, 0, 0, 0, 0, 0],
        );
        let a_q = feed_report(
            &mut st,
            &mut dec,
            &mut hk,
            [MOD_LCTRL | MOD_LSHIFT, 0, 0x14, 0, 0, 0, 0, 0],
        );
        assert_eq!(a_q.as_slice(), &[KeyAction::QuitDesktop]);
        let a_rel = feed_report(&mut st, &mut dec, &mut hk, [0; 8]);
        assert_eq!(a_rel[0], KeyAction::Swallow); // Q break swallowed

        // Simultaneous RCtrl + RShift + E -> ShutdownDesktop.
        let a_e = feed_report(
            &mut st,
            &mut dec,
            &mut hk,
            [MOD_RCTRL | MOD_RSHIFT, 0, 0x08, 0, 0, 0, 0, 0],
        );
        assert!(a_e.contains(&KeyAction::ShutdownDesktop));
        let a_rel2 = feed_report(&mut st, &mut dec, &mut hk, [0; 8]);
        assert_eq!(a_rel2[0], KeyAction::Swallow);

        // Ctrl + Alt + Q -> Exit.
        let a_exit = feed_report(
            &mut st,
            &mut dec,
            &mut hk,
            [MOD_LCTRL | MOD_LALT, 0, 0x14, 0, 0, 0, 0, 0],
        );
        assert!(a_exit.contains(&KeyAction::Exit));
        let _ = feed_report(&mut st, &mut dec, &mut hk, [0; 8]);
    }
}
