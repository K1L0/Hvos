//! TemplateVM & copy-on-write overlay slice registry (card 41.0).
//!
//! A fixed-size, heap-free (`no_std`) table of per-domain template bindings, protected by an
//! IRQ-safe spinlock. Each entry records the template lineage (`template_id`), the overlay mode,
//! the caller-declared trust zone and the `persist0` LBA slices that back the CoW root upperdir
//! and the isolated `/home`. The registry is metadata only — it never touches the disk, so a
//! binding costs ~120 bytes and grants no I/O capability by itself.
//!
//! Policy invariants enforced here (the hypercall layer only validates arguments):
//! - `CowPersist` is a persistent-zone concept: `[WORK]`/`[VAULT]` only (`-EPERM` for `[DISP]`),
//!   with non-zero, in-range slices.
//! - No two *active* domains may hold overlapping persistent slices (`-EBUSY`), which is what
//!   keeps each AppVM's `/home` and CoW delta private on the shared `persist0` disk.
//! - `CowVolatile` is the `[DISP]` mode and must carry zeroed LBA fields (`-EINVAL` when a caller
//!   passes persistent LBAs to a volatile overlay).
//! - `dom_destroy` drops the domain's binding via [`cleanup_domain`], so slot/frame accounting
//!   returns to baseline.

use crate::smp::IrqSpinLock;

use hv_abi::{Errno, HvResult, TemplateInfo, TemplateMode, TrustZone};

/// Maximum number of simultaneous template bindings (across all domains).
pub const MAX_TEMPLATE_ENTRIES: usize = 16;

/// One domain's template binding.
#[derive(Clone, Copy)]
struct TemplateEntry {
    used: bool,
    /// Domain the binding belongs to (`0` = unused slot).
    dom_id: u32,
    /// Trust zone the caller declared for the binding (`TrustZone` value).
    zone: u8,
    /// Stable template lineage id.
    template_id: u32,
    /// Overlay mode (`TemplateMode` as `u32`).
    mode: u32,
    cow_start_lba: u64,
    cow_sectors: u64,
    home_start_lba: u64,
    home_sectors: u64,
    /// CoW root-delta generation counter (`ResetCow` bumps it; `/home` is untouched).
    cow_generations: u64,
    name: [u8; 32],
}

impl TemplateEntry {
    const fn new() -> Self {
        Self {
            used: false,
            dom_id: 0,
            zone: 0,
            template_id: 0,
            mode: 0,
            cow_start_lba: 0,
            cow_sectors: 0,
            home_start_lba: 0,
            home_sectors: 0,
            cow_generations: 0,
            name: [0u8; 32],
        }
    }

    fn from_info(dom_id: u32, zone: u8, info: &TemplateInfo) -> Self {
        Self {
            used: true,
            dom_id,
            zone,
            template_id: info.template_id,
            mode: info.mode,
            cow_start_lba: info.cow_start_lba,
            cow_sectors: info.cow_sectors,
            home_start_lba: info.home_start_lba,
            home_sectors: info.home_sectors,
            cow_generations: info.cow_generations,
            name: info.name,
        }
    }

    fn info(&self) -> TemplateInfo {
        TemplateInfo {
            template_id: self.template_id,
            mode: self.mode,
            cow_start_lba: self.cow_start_lba,
            cow_sectors: self.cow_sectors,
            home_start_lba: self.home_start_lba,
            home_sectors: self.home_sectors,
            cow_generations: self.cow_generations,
            name: self.name,
        }
    }
}

/// Global registry (fixed table; no counters that could drift from the table itself).
struct TemplateRegistry {
    entries: [TemplateEntry; MAX_TEMPLATE_ENTRIES],
}

impl TemplateRegistry {
    const fn new() -> Self {
        Self {
            entries: [TemplateEntry::new(); MAX_TEMPLATE_ENTRIES],
        }
    }

    fn find(&self, dom_id: u32) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.used && e.dom_id == dom_id)
    }
}

// SAFETY: all access goes through `REGISTRY`, an IRQ-safe spinlock.
unsafe impl Sync for TemplateRegistry {}

static REGISTRY: IrqSpinLock<TemplateRegistry> = IrqSpinLock::new(TemplateRegistry::new());

/// End sector of `start..start + sectors`, rejecting a zero length or a 64-bit overflow.
fn slice_end(start: u64, sectors: u64) -> Result<u64, Errno> {
    if sectors == 0 {
        return Err(Errno::Inval);
    }
    start.checked_add(sectors).ok_or(Errno::Inval)
}

/// Half-open `[a_start, a_end)` and `[b_start, b_end)` overlap test.
fn overlaps(a_start: u64, a_end: u64, b_start: u64, b_end: u64) -> bool {
    a_start < b_end && b_start < a_end
}

/// Bind (or re-bind) `dom_id`'s template + CoW slice layout.
///
/// `zone` is the caller-declared `TrustZone` value. Rejects:
/// - `-EINVAL` for an unknown mode, a zero/overflowing slice length, or persistent LBAs on a
///   `CowVolatile`/`ReadOnlyBase` binding;
/// - `-EPERM` for `CowPersist` outside `[WORK]`/`[VAULT]`, or `CowVolatile` outside `[DISP]`;
/// - `-EBUSY` when either persistent slice overlaps a *different* live domain's binding;
/// - `-ENOMEM` when the table is full.
pub fn bind(dom_id: u32, zone: u8, info: &TemplateInfo) -> HvResult {
    let mode = info.mode().ok_or(Errno::Inval)?;
    let (cow_end, home_end) = match mode {
        TemplateMode::CowPersist => {
            if zone != TrustZone::Work as u8 && zone != TrustZone::Vault as u8 {
                return Err(Errno::Perm);
            }
            let cow_end = slice_end(info.cow_start_lba, info.cow_sectors)?;
            let home_end = slice_end(info.home_start_lba, info.home_sectors)?;
            // A single binding's two slices must be disjoint as well.
            if overlaps(info.cow_start_lba, cow_end, info.home_start_lba, home_end) {
                return Err(Errno::Inval);
            }
            (cow_end, home_end)
        }
        TemplateMode::CowVolatile => {
            if zone != TrustZone::Disposable as u8 {
                return Err(Errno::Perm);
            }
            if info.cow_start_lba != 0
                || info.cow_sectors != 0
                || info.home_start_lba != 0
                || info.home_sectors != 0
            {
                return Err(Errno::Inval);
            }
            (0, 0)
        }
        TemplateMode::ReadOnlyBase => {
            // A read-only base attaches no writable slice at all.
            if info.cow_start_lba != 0
                || info.cow_sectors != 0
                || info.home_start_lba != 0
                || info.home_sectors != 0
            {
                return Err(Errno::Inval);
            }
            (0, 0)
        }
    };

    let mut reg = REGISTRY.lock();
    // Cross-domain collision guard: a persistent slice may belong to exactly one live domain.
    if mode == TemplateMode::CowPersist {
        for e in reg.entries.iter() {
            if !e.used
                || e.dom_id == dom_id
                || TemplateMode::from_u32(e.mode) != Some(TemplateMode::CowPersist)
            {
                continue;
            }
            // `bind` validated these ends when the entry was inserted (checked_add only); a
            // saturated end can only come from an entry that passed the same validation.
            let e_cow_end = e.cow_start_lba.saturating_add(e.cow_sectors);
            let e_home_end = e.home_start_lba.saturating_add(e.home_sectors);
            if overlaps(info.cow_start_lba, cow_end, e.cow_start_lba, e_cow_end)
                || overlaps(info.home_start_lba, home_end, e.home_start_lba, e_home_end)
                || overlaps(info.cow_start_lba, cow_end, e.home_start_lba, e_home_end)
                || overlaps(info.home_start_lba, home_end, e.cow_start_lba, e_cow_end)
            {
                return Err(Errno::Busy);
            }
        }
    }
    let entry = TemplateEntry::from_info(dom_id, zone, info);
    match reg.find(dom_id) {
        Some(idx) => reg.entries[idx] = entry,
        None => {
            let Some(slot) = reg.entries.iter().position(|e| !e.used) else {
                return Err(Errno::NoMem);
            };
            reg.entries[slot] = entry;
        }
    }
    Ok(0)
}

/// Copy `dom_id`'s binding into a `TemplateInfo`; `-ENOENT` when nothing is bound.
pub fn query(dom_id: u32) -> Result<TemplateInfo, Errno> {
    let reg = REGISTRY.lock();
    let idx = reg.find(dom_id).ok_or(Errno::NoEnt)?;
    Ok(reg.entries[idx].info())
}

/// Discard the domain's CoW root delta: bump `cow_generations` and return the new value.
///
/// Only a CoW overlay (persistent or volatile) has a delta to reset; `ReadOnlyBase` is `-EINVAL`.
pub fn reset_cow(dom_id: u32) -> Result<u64, Errno> {
    let mut reg = REGISTRY.lock();
    let idx = reg.find(dom_id).ok_or(Errno::NoEnt)?;
    match TemplateMode::from_u32(reg.entries[idx].mode) {
        Some(TemplateMode::CowPersist) | Some(TemplateMode::CowVolatile) => {}
        _ => return Err(Errno::Inval),
    }
    reg.entries[idx].cow_generations = reg.entries[idx].cow_generations.wrapping_add(1);
    Ok(reg.entries[idx].cow_generations)
}

/// Drop `dom_id`'s binding; `-ENOENT` when nothing is bound.
pub fn unbind(dom_id: u32) -> HvResult {
    let mut reg = REGISTRY.lock();
    let idx = reg.find(dom_id).ok_or(Errno::NoEnt)?;
    reg.entries[idx] = TemplateEntry::new();
    Ok(0)
}

/// Active binding count (`TemplateOp::Stats`).
pub fn stats() -> u64 {
    REGISTRY.lock().entries.iter().filter(|e| e.used).count() as u64
}

/// Drop `dom_id`'s binding if present (called from `dom_destroy`). Returns the number removed.
pub fn cleanup_domain(dom_id: u32) -> usize {
    let mut reg = REGISTRY.lock();
    let mut dropped = 0;
    for e in reg.entries.iter_mut() {
        if e.used && e.dom_id == dom_id {
            *e = TemplateEntry::new();
            dropped += 1;
        }
    }
    dropped
}
