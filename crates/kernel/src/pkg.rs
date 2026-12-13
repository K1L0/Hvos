//! `hvpkg` package manifest registry (card 39.0).
//!
//! A fixed-size, heap-free (`no_std`) table of verified `HVPKG01` manifests, keyed by
//! `(owner_dom_id, name)` and protected by a spinlock. The registry stores only the manifest
//! metadata (name, version, digest, zone mask, payload length) — never the payload itself, so a
//! package entry costs ~120 bytes and cannot be used to smuggle data between domains.
//!
//! Trust-zone policy: a manifest may only be registered for a domain whose trust zone appears in
//! its `allowed_zones_mask` (`PKG_ZONE_WORK`/`PKG_ZONE_VAULT`/`PKG_ZONE_DISP`); anything else is
//! denied with `-EPERM`. Every mutation emits `TRACE_PKG` from the hypercall dispatcher, and
//! `cleanup_domain` drops a destroyed domain's entries with it.

use crate::smp::IrqSpinLock;

use hv_abi::{
    Errno, HvResult, PKG_NAME_MAX, PKG_PAYLOAD_MAX, PKG_VERSION_MAX, PkgAudit, PkgHeader, PkgInfo,
};

/// Maximum number of registry entries (across all domains).
pub const MAX_PKG_ENTRIES: usize = 64;

/// One registered package manifest.
#[derive(Clone, Copy)]
struct PkgEntry {
    used: bool,
    /// Domain that owns the entry (`0` = unused slot).
    owner_dom: u32,
    name: [u8; PKG_NAME_MAX],
    pkg_version: [u8; PKG_VERSION_MAX],
    allowed_zones_mask: u32,
    payload_len: u32,
    sha256: [u8; 32],
    /// Successful `Verify` calls since registration.
    verify_count: u32,
}

impl PkgEntry {
    const fn new() -> Self {
        Self {
            used: false,
            owner_dom: 0,
            name: [0u8; PKG_NAME_MAX],
            pkg_version: [0u8; PKG_VERSION_MAX],
            allowed_zones_mask: 0,
            payload_len: 0,
            sha256: [0u8; 32],
            verify_count: 0,
        }
    }

    fn matches(&self, owner_dom: u32, name: &[u8; PKG_NAME_MAX]) -> bool {
        self.used && self.owner_dom == owner_dom && self.name == *name
    }
}

/// Global registry state (entries + audit counters).
struct PkgRegistry {
    entries: [PkgEntry; MAX_PKG_ENTRIES],
    /// Successful `Verify` calls since boot.
    verified: u32,
    /// Rejected `Register`/`Verify` calls (bad magic/digest/length) since boot.
    rejected: u32,
    /// `Remove` calls that dropped an entry since boot.
    removed: u32,
    /// Zone-mask denials (`-EPERM`) since boot.
    deny_count: u32,
}

impl PkgRegistry {
    const fn new() -> Self {
        Self {
            entries: [PkgEntry::new(); MAX_PKG_ENTRIES],
            verified: 0,
            rejected: 0,
            removed: 0,
            deny_count: 0,
        }
    }

    fn find(&self, owner_dom: u32, name: &[u8; PKG_NAME_MAX]) -> Option<usize> {
        self.entries.iter().position(|e| e.matches(owner_dom, name))
    }

    fn registered(&self) -> u32 {
        self.entries.iter().filter(|e| e.used).count() as u32
    }

    fn total_bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter(|e| e.used)
            .map(|e| u64::from(e.payload_len))
            .sum()
    }
}

// SAFETY: all access goes through `REGISTRY`, an IRQ-safe spinlock.
unsafe impl Sync for PkgRegistry {}

static REGISTRY: IrqSpinLock<PkgRegistry> = IrqSpinLock::new(PkgRegistry::new());

/// Register a validated manifest for `owner_dom` acting from trust `zone`.
///
/// Rejects (`-EINVAL`) a bad magic/version, an empty or out-of-range zone mask, an oversized
/// payload, an empty name, or a SHA-256 mismatch; rejects (`-EPERM`) a zone not named in the
/// manifest; rejects (`-EEXIST`) a duplicate `(owner_dom, name)`; rejects (`-ENOMEM`) a full
/// table.
pub fn register(owner_dom: u32, zone: u8, header: &PkgHeader, payload: &[u8]) -> HvResult {
    if !header.is_valid() || !header.zones_valid() || header.name.iter().all(|&b| b == 0) {
        REGISTRY.lock().rejected += 1;
        return Err(Errno::Inval);
    }
    if header.payload_len as usize > PKG_PAYLOAD_MAX {
        REGISTRY.lock().rejected += 1;
        return Err(Errno::Inval);
    }
    if !header.zone_allows(zone) {
        let mut reg = REGISTRY.lock();
        reg.deny_count += 1;
        reg.rejected += 1;
        return Err(Errno::Perm);
    }
    if !header.sha256_matches(payload) {
        REGISTRY.lock().rejected += 1;
        return Err(Errno::Inval);
    }
    let mut reg = REGISTRY.lock();
    if reg.find(owner_dom, &header.name).is_some() {
        return Err(Errno::Exist);
    }
    let Some(slot) = reg.entries.iter().position(|e| !e.used) else {
        return Err(Errno::NoMem);
    };
    reg.entries[slot] = PkgEntry {
        used: true,
        owner_dom,
        name: header.name,
        pkg_version: header.pkg_version,
        allowed_zones_mask: header.allowed_zones_mask,
        payload_len: header.payload_len,
        sha256: header.sha256,
        verify_count: 0,
    };
    Ok(0)
}

/// Copy the registry entry for `(owner_dom, name)` into `PkgInfo`; `-ENOENT` when absent.
pub fn query(owner_dom: u32, name: &[u8; PKG_NAME_MAX]) -> Result<PkgInfo, Errno> {
    let reg = REGISTRY.lock();
    let idx = reg.find(owner_dom, name).ok_or(Errno::NoEnt)?;
    let e = &reg.entries[idx];
    Ok(PkgInfo {
        name: e.name,
        pkg_version: e.pkg_version,
        allowed_zones_mask: e.allowed_zones_mask,
        payload_len: e.payload_len,
        sha256: e.sha256,
        owner_dom: e.owner_dom,
        verify_count: e.verify_count,
    })
}

/// Verify `payload` against the digest stored for `(owner_dom, header.name)`.
///
/// The manifest header must still be structurally valid (`-EINVAL`), the entry must exist
/// (`-ENOENT`), and the payload length + digest must match the registered manifest
/// (`-EINVAL` on tamper).
pub fn verify(owner_dom: u32, header: &PkgHeader, payload: &[u8]) -> HvResult {
    if !header.is_valid() {
        REGISTRY.lock().rejected += 1;
        return Err(Errno::Inval);
    }
    let mut reg = REGISTRY.lock();
    let idx = match reg.find(owner_dom, &header.name) {
        Some(i) => i,
        None => return Err(Errno::NoEnt),
    };
    let e = &reg.entries[idx];
    if payload.len() != e.payload_len as usize || hv_abi::sha256(payload) != e.sha256 {
        reg.rejected += 1;
        return Err(Errno::Inval);
    }
    reg.entries[idx].verify_count += 1;
    reg.verified += 1;
    Ok(0)
}

/// Registry counters (`PkgAudit`).
pub fn audit() -> PkgAudit {
    let reg = REGISTRY.lock();
    PkgAudit {
        registered: reg.registered(),
        verified: reg.verified,
        rejected: reg.rejected,
        removed: reg.removed,
        total_bytes: reg.total_bytes(),
        deny_count: reg.deny_count,
        _pad: 0,
    }
}

/// Drop the `(owner_dom, name)` entry; `-ENOENT` when absent.
pub fn remove(owner_dom: u32, name: &[u8; PKG_NAME_MAX]) -> HvResult {
    let mut reg = REGISTRY.lock();
    let idx = reg.find(owner_dom, name).ok_or(Errno::NoEnt)?;
    reg.entries[idx] = PkgEntry::new();
    reg.removed += 1;
    Ok(0)
}

/// Drop every entry owned by `owner_dom` (called from `dom_destroy`). Returns the count removed.
pub fn cleanup_domain(owner_dom: u32) -> usize {
    let mut reg = REGISTRY.lock();
    let mut dropped = 0;
    for e in reg.entries.iter_mut() {
        if e.used && e.owner_dom == owner_dom {
            *e = PkgEntry::new();
            dropped += 1;
        }
    }
    dropped
}
