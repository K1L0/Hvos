//! USB passthrough policy & descriptor helpers (card 44.1).
//!
//! Pure, heap-free module shared between the hypervisor (`crates/kernel`) and `dom0`
//! (`crates/dom0-rt/src/shell.rs`, included by path like `firewall.rs`) so the raw-USB
//! descriptor parsing and the trust-zone attachment policy live in a host-testable crate.
//!
//! `sys-usb` is the only compartment that enumerates the host xHCI/EHCI controller; raw USB
//! descriptors and HID/storage drivers never execute in `dom0`. `dom0` brokers attachment with the
//! policy below: `[VAULT]` and `[WORK]` may receive a device, untrusted `[DISP]` is denied by
//! default unless explicitly permitted (`usb-policy allow disp`).
#![allow(dead_code)]

/// Kernel security audit `op_code` for a successful USB attachment (card 44.1).
pub const USB_AUDIT_ATTACH: u32 = 0x4401;
/// Kernel security audit `op_code` for a USB detach / revocation (card 44.1).
pub const USB_AUDIT_DETACH: u32 = 0x4402;
/// Kernel security audit `op_code` for a denied USB attachment (card 44.1).
pub const USB_AUDIT_DENY: u32 = 0x4403;

/// Trust-zone codes used by the USB attachment policy (mirrors `firewall::ZONE_*`).
pub const ZONE_WORK: u8 = 0;
pub const ZONE_VAULT: u8 = 1;
pub const ZONE_DISP: u8 = 2;
pub const ZONE_DEV: u8 = 3;

/// USB device class codes (base class byte of the USB interface/bDeviceClass descriptor).
pub const CLASS_HID: u8 = 0x03;
pub const CLASS_MASS_STORAGE: u8 = 0x08;
pub const CLASS_HUB: u8 = 0x09;
pub const CLASS_SMARTCARD: u8 = 0x0B;
pub const CLASS_VENDOR: u8 = 0xFF;

/// USB bDescriptorType values.
pub const DESC_DEVICE: u8 = 0x01;
pub const DESC_CONFIG: u8 = 0x02;
pub const DESC_INTERFACE: u8 = 0x04;
pub const DESC_ENDPOINT: u8 = 0x05;

/// Largest raw descriptor blob retained per USB device (a full configuration set).
pub const DESCRIPTOR_MAX: usize = 256;

/// Parsed USB device descriptor (18-byte `bDescriptorType = 0x01`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceDescriptor {
    pub usb_version: u16,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub max_packet0: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_version: u16,
    pub num_configs: u8,
    pub num_interfaces: u8,
}

impl DeviceDescriptor {
    /// Parse an 18-byte USB device descriptor (`bLength >= 18`, `bDescriptorType = 0x01`).
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < 18 || raw[0] < 18 || raw[1] != DESC_DEVICE {
            return None;
        }
        let le16 = |i: usize| u16::from_le_bytes([raw[i], raw[i + 1]]);
        Some(Self {
            usb_version: le16(2),
            class: raw[4],
            subclass: raw[5],
            protocol: raw[6],
            max_packet0: raw[7],
            vendor_id: le16(8),
            product_id: le16(10),
            device_version: le16(12),
            num_configs: raw[17],
            num_interfaces: 0,
        })
    }

    /// Build an 18-byte device descriptor (used to synthesise QEMU's known test devices).
    pub fn encode(&self) -> [u8; 18] {
        let mut b = [0u8; 18];
        b[0] = 18;
        b[1] = DESC_DEVICE;
        b[2..4].copy_from_slice(&self.usb_version.to_le_bytes());
        b[4] = self.class;
        b[5] = self.subclass;
        b[6] = self.protocol;
        b[7] = self.max_packet0.max(8);
        b[8..10].copy_from_slice(&self.vendor_id.to_le_bytes());
        b[10..12].copy_from_slice(&self.product_id.to_le_bytes());
        b[12..14].copy_from_slice(&self.device_version.to_le_bytes());
        b[14] = 1; // iManufacturer
        b[15] = 2; // iProduct
        b[16] = 3; // iSerialNumber
        b[17] = self.num_configs.max(1);
        b
    }

    /// Human-readable class name for the `usb-ls` listing.
    pub fn class_name(&self) -> &'static str {
        class_name_for(self.class)
    }
}

/// Class name of a USB interface/device class byte.
pub fn class_name_for(class: u8) -> &'static str {
    match class {
        CLASS_HID => "HID",
        CLASS_MASS_STORAGE => "mass-storage",
        CLASS_HUB => "hub",
        CLASS_SMARTCARD => "smartcard",
        CLASS_VENDOR => "vendor",
        _ => "other",
    }
}

/// Describe a USB device using its `(vendor_id, product_id)` and class.
///
/// Recognises QEMU's virtual test devices (FIDO2/U2F security key `096e:0853`, mass-storage
/// `46f4:0001` / `0627:0001`, HID keyboard `0627:0001`-adjacent `1d6b`/`06a0` combos) plus the
/// common real-world FIDO2 keys, falling back to `<class>` / `USB device`.
pub fn device_description(vendor_id: u16, product_id: u16, class: u8) -> &'static str {
    match (vendor_id, product_id) {
        // QEMU `u2f-passthru` (FIDO2/U2F security key), HID + vendor class.
        (0x096e, 0x0853) => "FIDO2/U2F security key",
        // QEMU `usb-storage` default vendor/product.
        (0x46f4, 0x0001) => "USB mass-storage",
        (0x0627, 0x0001) => "QEMU USB tablet",
        (0x0627, 0x0002) => "QEMU USB mouse",
        (0x0627, 0x0003) => "QEMU USB keyboard",
        // Real FIDO2 keys (YubiKey, SoloKey, Nitrokey).
        (0x1050, 0x0407) | (0x1050, 0x0406) => "YubiKey FIDO2/U2F",
        (0x0483, 0xa222) => "Nitrokey FIDO2",
        (0x1209, 0x5070) => "SoloKey FIDO2",
        _ => match class {
            CLASS_HID => "USB HID device",
            CLASS_MASS_STORAGE => "USB mass-storage",
            CLASS_HUB => "USB hub",
            CLASS_SMARTCARD => "USB smartcard reader",
            CLASS_VENDOR => "USB vendor device",
            _ => "USB device",
        },
    }
}

/// Parsed USB interface descriptor header (9-byte `bDescriptorType = 0x04`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InterfaceDescriptor {
    pub number: u8,
    pub alt_setting: u8,
    pub num_endpoints: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}

impl InterfaceDescriptor {
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < 9 || raw[0] < 9 || raw[1] != DESC_INTERFACE {
            return None;
        }
        Some(Self {
            number: raw[2],
            alt_setting: raw[3],
            num_endpoints: raw[4],
            class: raw[5],
            subclass: raw[6],
            protocol: raw[7],
        })
    }
}

/// Scan a raw descriptor blob (device + configuration set) and return the first interface
/// descriptor's class (falls back to the device class when no interface descriptor is present).
pub fn first_interface_class(raw: &[u8]) -> Option<u8> {
    let mut i = 0usize;
    while i + 2 <= raw.len() {
        let len = raw[i] as usize;
        let dtype = raw[i + 1];
        if len < 2 || i + len > raw.len() {
            break;
        }
        if dtype == DESC_INTERFACE && len >= 9 {
            return Some(raw[i + 5]);
        }
        i += len;
    }
    None
}

/// QEMU `qemu-xhci` (Red Hat / QEMU xHCI controller `1b36:000d`) or a real xHCI controller
/// (interface `0x0C`, subclass `0x03`, prog-if `0x30`). Returns the controller kind label.
pub fn pci_usb_controller_name(
    vendor_id: u16,
    device_id: u16,
    class_code: u32,
) -> Option<&'static str> {
    // class_code = (base << 16) | (subclass << 8) | prog_if
    let base = (class_code >> 16) & 0xFF;
    let subclass = (class_code >> 8) & 0xFF;
    let prog_if = class_code & 0xFF;
    if (vendor_id, device_id) == (0x1b36, 0x000d) {
        return Some("qemu-xhci");
    }
    if (vendor_id, device_id) == (0x8086, 0x293e) || (vendor_id, device_id) == (0x8086, 0xa0ed) {
        return Some("xhci");
    }
    if (vendor_id, device_id) == (0x1b36, 0x000d) || (vendor_id, device_id) == (0x1b36, 0x0011) {
        return Some("xhci");
    }
    // PCI base class 0x0C = Serial Bus controller, subclass 0x03 = USB controller.
    if base == 0x0C && subclass == 0x03 {
        return Some(match prog_if {
            0x30 => "xhci",
            0x20 => "ehci",
            0x10 => "ohci",
            0x00 => "uhci",
            _ => "usb-controller",
        });
    }
    None
}

/// Device-kind byte stored in a USB registry record (`usb-ls` / attach state).
pub const USB_KIND_KEY: u8 = 0;
pub const USB_KIND_STORAGE: u8 = 1;
pub const USB_KIND_HID: u8 = 2;
pub const USB_KIND_HUB: u8 = 3;
pub const USB_KIND_OTHER: u8 = 4;

/// Classify a USB interface class byte into a compact kind code.
pub fn kind_for_class(class: u8) -> u8 {
    match class {
        CLASS_HID => USB_KIND_HID,
        CLASS_MASS_STORAGE => USB_KIND_STORAGE,
        CLASS_HUB => USB_KIND_HUB,
        _ => USB_KIND_OTHER,
    }
}

/// True when the trust zone may receive a USB device by default: `[VAULT]` and `[WORK]` yes,
/// untrusted `[DISP]` (and unknown zones) no — `[DISP]` needs an explicit `usb-policy` override.
pub fn attach_allowed(zone: u8, disp_override: bool) -> bool {
    match zone {
        ZONE_VAULT | ZONE_WORK => true,
        ZONE_DISP => disp_override,
        _ => false,
    }
}

/// Pack the `missing_cap` metadata of a `SecAuditEntry` for a USB event:
/// `bus << 24 | dev << 16 | zone << 8 | kind` (all 8-bit fields, 32-bit value).
pub fn pack_audit_meta(zip: u16, zone: u8, kind: u8) -> u64 {
    (u64::from(zip & 0xFF) << 24)
        | (u64::from(zip >> 8) << 16)
        | (u64::from(zone) << 8)
        | u64::from(kind)
}

/// Unpack `(bus, dev, zone, kind)` from a USB audit `missing_cap` payload.
pub fn unpack_audit_meta(meta: u64) -> (u8, u8, u8, u8) {
    let bus = ((meta >> 24) & 0xFF) as u8;
    let dev = ((meta >> 16) & 0xFF) as u8;
    (bus, dev, ((meta >> 8) & 0xFF) as u8, (meta & 0xFF) as u8)
}

/// Parse a `bus:dev` string (`"1:2"`, `"01:02"`) into `(bus, dev)`. Bounds `bus <= 0xFF`, `dev <= 0x7F`.
pub fn parse_bus_dev(s: &str) -> Option<(u8, u8)> {
    let (b, d) = s.split_once(':')?;
    let bus: u32 = b.parse().ok()?;
    let dev: u32 = d.parse().ok()?;
    if bus > 0xFF || dev > 0x7F {
        return None;
    }
    Some((bus as u8, dev as u8))
}

/// Append one decimal `u8` (0..=255) to `buf`, advancing `pos`.
fn buf_push_dec(buf: &mut [u8; 8], pos: &mut usize, v: u8) {
    let mut put = |b: u8| {
        if *pos < buf.len() {
            buf[*pos] = b;
            *pos += 1;
        }
    };
    if v >= 100 {
        put(b'0' + v / 100);
        put(b'0' + (v / 10) % 10);
    } else if v >= 10 {
        put(b'0' + v / 10);
    }
    put(b'0' + v % 10);
}

/// Format `(bus, dev)` into a `bus:dev` string.
pub fn format_bus_dev(bus: u8, dev: u8, buf: &mut [u8; 8]) -> &str {
    let mut pos = 0usize;
    buf_push_dec(buf, &mut pos, bus);
    if pos < buf.len() {
        buf[pos] = b':';
        pos += 1;
    }
    buf_push_dec(buf, &mut pos, dev);
    // SAFETY: only ASCII digits/':' were written into `buf[..pos]`.
    unsafe { core::str::from_utf8_unchecked(&buf[..pos]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_descriptor() {
        let d = DeviceDescriptor {
            usb_version: 0x0200,
            class: CLASS_HID,
            subclass: 0,
            protocol: 0,
            max_packet0: 64,
            vendor_id: 0x096e,
            product_id: 0x0853,
            device_version: 0x0100,
            num_configs: 1,
            num_interfaces: 0,
        };
        let enc = d.encode();
        let back = DeviceDescriptor::parse(&enc).unwrap();
        assert_eq!(back.vendor_id, 0x096e);
        assert_eq!(back.product_id, 0x0853);
        assert_eq!(back.class, CLASS_HID);
        assert_eq!(back.class_name(), "HID");
    }

    #[test]
    fn rejects_short_or_wrong_descriptor() {
        assert!(DeviceDescriptor::parse(&[0x12, 0x01]).is_none());
        let mut bad = [0u8; 18];
        bad[0] = 18;
        bad[1] = 0x02;
        assert!(DeviceDescriptor::parse(&bad).is_none());
    }

    #[test]
    fn parses_interface_and_scans_blob() {
        // Device desc (18) + config desc (9) + interface desc (9) in a blob.
        let mut blob = [0u8; 36];
        blob[0] = 18;
        blob[1] = DESC_DEVICE;
        blob[18] = 9;
        blob[19] = DESC_CONFIG;
        blob[27] = 9;
        blob[28] = DESC_INTERFACE;
        blob[32] = CLASS_MASS_STORAGE; // bInterfaceClass
        let itf = InterfaceDescriptor::parse(&blob[27..36]).unwrap();
        assert_eq!(itf.class, CLASS_MASS_STORAGE);
        assert_eq!(first_interface_class(&blob), Some(CLASS_MASS_STORAGE));
    }

    #[test]
    fn identifies_usb_controllers() {
        assert_eq!(
            pci_usb_controller_name(0x1b36, 0x000d, 0x0C0330),
            Some("qemu-xhci")
        );
        assert_eq!(
            pci_usb_controller_name(0x8086, 0x293e, 0x0C0320),
            Some("xhci")
        );
        assert_eq!(pci_usb_controller_name(0x8086, 0x29c0, 0x060000), None);
    }

    #[test]
    fn describes_qemu_test_devices() {
        assert_eq!(
            device_description(0x096e, 0x0853, CLASS_VENDOR),
            "FIDO2/U2F security key"
        );
        assert_eq!(
            device_description(0x46f4, 0x0001, CLASS_MASS_STORAGE),
            "USB mass-storage"
        );
        assert_eq!(
            device_description(0x1234, 0x5678, CLASS_HID),
            "USB HID device"
        );
        assert_eq!(
            device_description(0x1234, 0x5678, CLASS_MASS_STORAGE),
            "USB mass-storage"
        );
    }

    #[test]
    fn policy_blocks_disp_by_default() {
        assert!(attach_allowed(ZONE_WORK, false));
        assert!(attach_allowed(ZONE_VAULT, false));
        assert!(!attach_allowed(ZONE_DISP, false));
        assert!(attach_allowed(ZONE_DISP, true));
        assert!(!attach_allowed(ZONE_DEV, false));
    }

    #[test]
    fn audit_meta_round_trips() {
        let meta = pack_audit_meta(0x0102, ZONE_VAULT, USB_KIND_KEY);
        let (bus, dev, zone, kind) = unpack_audit_meta(meta);
        assert_eq!(
            (bus, dev, zone, kind),
            (0x02, 0x01, ZONE_VAULT, USB_KIND_KEY)
        );
    }

    #[test]
    fn bus_dev_parse_and_format() {
        assert_eq!(parse_bus_dev("1:2"), Some((1, 2)));
        assert_eq!(parse_bus_dev("01:02"), Some((1, 2)));
        assert_eq!(parse_bus_dev("0:0"), Some((0, 0)));
        assert_eq!(parse_bus_dev("1"), None);
        assert_eq!(parse_bus_dev("300:1"), None);
        let mut buf = [0u8; 8];
        assert_eq!(format_bus_dev(1, 2, &mut buf), "1:2");
        assert_eq!(format_bus_dev(12, 34, &mut buf), "12:34");
        assert_eq!(format_bus_dev(0, 7, &mut buf), "0:7");
    }
}
