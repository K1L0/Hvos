//! Hypervisor USB device registry & attachment policy (card 44.1).
//!
//! `sys-usb` (the unprivileged USB compartment) is the only domain that enumerates the host
//! xHCI/EHCI controller and parses raw USB descriptors. It records every enumerated device in
//! this bounded, heap-free registry via `Hc::DomUsbOp(UsbRegister)`. `dom0` brokers
//! `usb-attach`/`usb-detach` against the target trust zone: `[VAULT]`/`[WORK]` may receive a
//! device, untrusted `[DISP]` is denied unless explicitly permitted (`-EPERM`, audited).
//!
//! Every attach/detach/deny appends a `SecAuditEntry` to the kernel security audit ring
//! (`USB_AUDIT_ATTACH`/`USB_AUDIT_DETACH`/`USB_AUDIT_DENY`) so `dom0> sec-audit` decodes it.
//! The registry is metadata only, and is reset on `UsbReset` (`sys-usb-restart`).

use crate::smp::IrqSpinLock;

use hv_abi::{
    Errno, HvResult, TrustZone, USB_AUDIT_ATTACH, USB_AUDIT_DENY, USB_AUDIT_DETACH, USB_DESC_MAX,
    USB_MAX_DEVICES, UsbDevice, UsbDeviceReq, UsbStats,
};

/// One registered USB device.
#[derive(Clone, Copy)]
struct UsbEntry {
    used: bool,
    /// Domain that currently holds the device (`0` = `sys-usb` / unassigned).
    attached_dom: u32,
    /// Trust zone code (`TrustZone`) of `attached_dom` (0 when unattached).
    attached_zone: u8,
    bus: u8,
    dev: u8,
    class: u8,
    kind: u8,
    vendor_id: u16,
    product_id: u16,
    desc_len: u16,
    name_len: u8,
    descriptors: [u8; USB_DESC_MAX],
    name: [u8; 24],
}

impl UsbEntry {
    const fn new() -> Self {
        Self {
            used: false,
            attached_dom: 0,
            attached_zone: 0,
            bus: 0,
            dev: 0,
            class: 0,
            kind: 0,
            vendor_id: 0,
            product_id: 0,
            desc_len: 0,
            name_len: 0,
            descriptors: [0u8; USB_DESC_MAX],
            name: [0u8; 24],
        }
    }

    fn from_req(req: &UsbDeviceReq) -> Self {
        let desc_len = (req.desc_len as usize).min(USB_DESC_MAX) as u16;
        let name_len = (req.name_len as usize).min(24) as u8;
        Self {
            used: true,
            attached_dom: 0,
            attached_zone: 0,
            bus: req.bus,
            dev: req.dev,
            class: req.class,
            kind: req.kind,
            vendor_id: req.vendor_id,
            product_id: req.product_id,
            desc_len,
            name_len,
            descriptors: req.descriptors,
            name: req.name,
        }
    }

    fn snapshot(&self) -> UsbDevice {
        UsbDevice {
            bus: self.bus,
            dev: self.dev,
            class: self.class,
            kind: self.kind,
            vendor_id: self.vendor_id,
            product_id: self.product_id,
            attached_dom: self.attached_dom,
            attached_zone: self.attached_zone,
            desc_len: self.desc_len,
            name_len: self.name_len,
            _pad: [0u8; 2],
            descriptors: self.descriptors,
            name: self.name,
        }
    }
}

/// Global registry state + counters.
struct UsbRegistry {
    entries: [UsbEntry; USB_MAX_DEVICES],
    attaches: u32,
    denies: u32,
}

impl UsbRegistry {
    const fn new() -> Self {
        Self {
            entries: [UsbEntry::new(); USB_MAX_DEVICES],
            attaches: 0,
            denies: 0,
        }
    }

    fn find(&self, bus: u8, dev: u8) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.used && e.bus == bus && e.dev == dev)
    }
}

// SAFETY: all access goes through `REGISTRY`, an IRQ-safe spinlock.
unsafe impl Sync for UsbRegistry {}

static REGISTRY: IrqSpinLock<UsbRegistry> = IrqSpinLock::new(UsbRegistry::new());

/// Packed audit metadata for a USB device: `bus << 24 | dev << 16 | zone << 8 | kind`.
fn audit_meta(bus: u8, dev: u8, zone: u8, kind: u8) -> u64 {
    (u64::from(bus) << 24) | (u64::from(dev) << 16) | (u64::from(zone) << 8) | u64::from(kind)
}

/// True when `zone` may receive a USB device: `[VAULT]`/`[WORK]` by default, untrusted `[DISP]`
/// only with an explicit `usb-policy allow disp` override.
pub fn attach_zone_allowed(zone: u8, override_disp: bool) -> bool {
    let work = TrustZone::Work as u8;
    let vault = TrustZone::Vault as u8;
    let disp = TrustZone::Disposable as u8;
    match zone {
        z if z == work || z == vault => true,
        z if z == disp => override_disp,
        _ => false,
    }
}

/// Register (or update) a USB device enumerated by `sys-usb`. Returns 0.
pub fn register(req: &UsbDeviceReq) -> HvResult {
    if req.bus == 0 || req.dev == 0 {
        return Err(Errno::Inval);
    }
    let mut reg = REGISTRY.lock();
    let entry = UsbEntry::from_req(req);
    match reg.find(req.bus, req.dev) {
        Some(idx) => {
            // Re-enumeration: keep any active attachment state.
            let att = reg.entries[idx].attached_dom;
            let az = reg.entries[idx].attached_zone;
            reg.entries[idx] = entry;
            reg.entries[idx].attached_dom = att;
            reg.entries[idx].attached_zone = az;
        }
        None => {
            let Some(slot) = reg.entries.iter().position(|e| !e.used) else {
                return Err(Errno::NoMem);
            };
            reg.entries[slot] = entry;
        }
    }
    Ok(0)
}

/// Attach `bus:dev` to `target_dom` in trust zone `zone` (`target_dom == 0` detaches).
///
/// Returns the new `attached_dom` (0 on detach). `-EPERM` when the zone is not allowed (audited
/// as `USB_AUDIT_DENY`), `-ENOENT` when the device is not registered. Audit events: attach ->
/// `USB_AUDIT_ATTACH`, detach -> `USB_AUDIT_DETACH`.
pub fn attach(
    bus: u8,
    dev: u8,
    target_dom: u32,
    zone: u8,
    override_disp: bool,
) -> Result<u64, Errno> {
    let mut reg = REGISTRY.lock();
    let idx = reg.find(bus, dev).ok_or(Errno::NoEnt)?;
    let kind = reg.entries[idx].kind;
    if target_dom == 0 {
        reg.entries[idx].attached_dom = 0;
        reg.entries[idx].attached_zone = 0;
        let meta = audit_meta(bus, dev, 0, kind);
        drop(reg);
        crate::hypercall::audit_event(target_dom, USB_AUDIT_DETACH, meta);
        return Ok(0);
    }
    if !attach_zone_allowed(zone, override_disp) {
        reg.denies = reg.denies.saturating_add(1);
        let meta = audit_meta(bus, dev, zone, kind);
        drop(reg);
        crate::hypercall::audit_event(target_dom, USB_AUDIT_DENY, meta);
        return Err(Errno::Perm);
    }
    reg.entries[idx].attached_dom = target_dom;
    reg.entries[idx].attached_zone = zone;
    reg.attaches = reg.attaches.saturating_add(1);
    let meta = audit_meta(bus, dev, zone, kind);
    drop(reg);
    crate::hypercall::audit_event(target_dom, USB_AUDIT_ATTACH, meta);
    Ok(u64::from(target_dom))
}

/// Detach `bus:dev` from any domain, returning it to `sys-usb`. Returns 0.
pub fn detach(bus: u8, dev: u8) -> HvResult {
    let mut reg = REGISTRY.lock();
    let idx = reg.find(bus, dev).ok_or(Errno::NoEnt)?;
    let was_attached = reg.entries[idx].attached_dom;
    let kind = reg.entries[idx].kind;
    reg.entries[idx].attached_dom = 0;
    reg.entries[idx].attached_zone = 0;
    drop(reg);
    if was_attached != 0 {
        let meta = audit_meta(bus, dev, 0, kind);
        crate::hypercall::audit_event(was_attached, USB_AUDIT_DETACH, meta);
    }
    Ok(0)
}

/// Snapshot one registry entry; `-ENOENT` when not registered.
pub fn query(bus: u8, dev: u8) -> Result<UsbDevice, Errno> {
    let reg = REGISTRY.lock();
    let idx = reg.find(bus, dev).ok_or(Errno::NoEnt)?;
    Ok(reg.entries[idx].snapshot())
}

/// Snapshot up to `max` registry entries into `out` in registration order; returns the count.
pub fn list(max: usize, out: &mut [UsbDevice]) -> usize {
    let reg = REGISTRY.lock();
    let mut n = 0usize;
    for e in reg.entries.iter() {
        if !e.used {
            continue;
        }
        if n >= max || n >= out.len() {
            break;
        }
        out[n] = e.snapshot();
        n += 1;
    }
    n
}

/// Registry counters.
pub fn stats() -> UsbStats {
    let reg = REGISTRY.lock();
    let devices = reg.entries.iter().filter(|e| e.used).count() as u32;
    let attached = reg
        .entries
        .iter()
        .filter(|e| e.used && e.attached_dom != 0)
        .count() as u32;
    UsbStats {
        devices,
        attached,
        attaches: reg.attaches,
        denies: reg.denies,
    }
}

/// Clear every registry entry and reset counters (called by `UsbReset` / `sys-usb-restart`).
pub fn reset() {
    let mut reg = REGISTRY.lock();
    for e in reg.entries.iter_mut() {
        *e = UsbEntry::new();
    }
    reg.attaches = 0;
    reg.denies = 0;
}
