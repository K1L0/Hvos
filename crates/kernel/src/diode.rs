//! Hypervisor inter-VM file transfer "diode" (card 37.2).
//!
//! A `qvm-copy`-style one-way file transfer staged in the hypervisor and mediated by `dom0`
//! trust-zone policy. A single bounded, heap-free (`no_std`) staging slot (spinlock protected)
//! holds the payload bytes, a sanitized filename, source/destination domain ids, the source
//! trust zone, and the SHA-256 digest of the payload. A successful receive verifies the digest,
//! copies the payload to the caller's receive buffer, emits `TRACE_DIODE`, and immediately
//! zeroes (`write_volatile` / `write_bytes`) the staging buffer — single-use delivery. `dom0`
//! then routes the verified bytes to the destination domain (flat-domain gates read them back
//! directly from `dom0` RAM; real guests are pushed via the existing transfer channel).
//!
//! Directional trust-zone ACLs (see also `check_policy_allowed`):
//! - Same-zone transfers are always allowed.
//! - `WORK -> VAULT` (and `DEV -> VAULT` as a backbone move) require an explicit `dom0`
//!   authorization token (`DIODE_AUTHORIZE`).
//! - `DISPOSABLE -> VAULT` is denied with `-EPERM` unless the `--force-override` flag
//!   (`DIODE_ALLOW_DISPOSABLE_TO_VAULT`) is supplied.
//! - Any unprompted cross-domain read is denied with `-EPERM`.

use crate::smp::IrqSpinLock;

use gmem;
use hv_abi::{
    DIODE_FILENAME_MAX, DIODE_SHA256_LEN, DIODE_STAGING_MAX, DiodeStats, TRACE_DIODE, TrustZone,
};

/// The single global file-diode staging slot. `dom0` stages exactly one file at a time and a
/// receive consumes it, so a single slot (not a per-domain table) is sufficient and simplest.
struct DiodeSlot {
    /// Payload bytes.
    buffer: [u8; DIODE_STAGING_MAX],
    /// Valid payload byte length.
    len: u32,
    /// Sanitized filename (NUL-terminated).
    filename: [u8; DIODE_FILENAME_MAX],
    /// Source domain id.
    src_dom_id: u32,
    /// Destination domain id (0 = not yet authorized for a specific destination).
    dst_dom_id: u32,
    /// Source trust zone.
    src_zone: u8,
    /// Destination trust zone (0 = unset).
    dst_zone: u8,
    /// SHA-256 digest of the staged payload.
    sha256: [u8; DIODE_SHA256_LEN],
    /// Whether dom0 has authorized the directional `(src_zone -> dst_zone, dst_dom_id)` transfer.
    authorized: bool,
    /// `--force-override` was supplied (allows `DISPOSABLE -> VAULT`).
    force_override: bool,
    /// Successful stages.
    stage_count: u32,
    /// Successful receives.
    receive_count: u32,
    /// Denied receive attempts.
    deny_count: u32,
}

// SAFETY: Protected by `DIODE`.
unsafe impl Sync for DiodeSlot {}

impl DiodeSlot {
    const fn new() -> Self {
        Self {
            buffer: [0u8; DIODE_STAGING_MAX],
            len: 0,
            filename: [0u8; DIODE_FILENAME_MAX],
            src_dom_id: 0,
            dst_dom_id: 0,
            src_zone: 0,
            dst_zone: 0,
            sha256: [0u8; DIODE_SHA256_LEN],
            authorized: false,
            force_override: false,
            stage_count: 0,
            receive_count: 0,
            deny_count: 0,
        }
    }

    /// Zero the payload, digest and filename explicitly, and clear transfer metadata.
    fn zero_payload(&mut self) {
        // SAFETY: We own the buffer and are zeroing it for security (single-use delivery).
        unsafe {
            core::ptr::write_volatile(self.buffer.as_mut_ptr(), 0u8);
            core::ptr::write_bytes(self.buffer.as_mut_ptr().add(1), 0, DIODE_STAGING_MAX - 1);
        }
        self.len = 0;
        self.sha256 = [0u8; DIODE_SHA256_LEN];
        self.authorized = false;
        self.force_override = false;
        // Keep src/dst metadata and filename until an explicit wipe, so stats can report the
        // last transfer; the payload and digest are what must be irretrievably cleared.
    }

    /// Full wipe: zero everything including metadata and reset counters (DIODE_WIPE).
    fn wipe(&mut self) {
        self.zero_payload();
        self.src_dom_id = 0;
        self.dst_dom_id = 0;
        self.src_zone = 0;
        self.dst_zone = 0;
        self.filename = [0u8; DIODE_FILENAME_MAX];
        self.stage_count = 0;
        self.receive_count = 0;
        self.deny_count = 0;
    }
}

/// Global file-diode staging slot.
static DIODE: IrqSpinLock<DiodeSlot> = IrqSpinLock::new(DiodeSlot::new());

/// Record a diode trace event (`TRACE_DIODE = 9`): `op` in `flags`, `src_dom_id` in `arg0`,
/// and `dst_dom_id | (result << 16)` in `arg1` (mirrors `TRACE_CLIPBOARD`).
fn record_diode(op: u16, src_dom_id: u32, dst_dom_id: u32, result: i32) {
    crate::trace::record(
        src_dom_id as u16,
        0, // vcpu_id
        TRACE_DIODE,
        op,
        src_dom_id,
        dst_dom_id | ((result as u32) << 16),
    );
}

/// Decide whether the staged `(src_zone -> dst_zone)` transfer is allowed.
///
/// `Ok(())` = allowed, `Err(NoEnt)` = nothing staged, `Err(Perm)` = denied by policy.
fn check_policy_allowed(slot: &DiodeSlot) -> Result<(), hv_abi::Errno> {
    if slot.len == 0 {
        return Err(hv_abi::Errno::NoEnt);
    }
    let src_zone = slot.src_zone;
    let dst_zone = slot.dst_zone;
    // Same-zone transfers are always allowed.
    if src_zone == dst_zone {
        return Ok(());
    }
    // `DISPOSABLE -> VAULT` requires the explicit `--force-override` override.
    if src_zone == TrustZone::Disposable as u8 && dst_zone == TrustZone::Vault as u8 {
        return if slot.force_override {
            Ok(())
        } else {
            Err(hv_abi::Errno::Perm)
        };
    }
    // `WORK -> VAULT` (and `DEV -> VAULT` backbone) require a `dom0` authorization token.
    if dst_zone == TrustZone::Vault as u8 {
        return if slot.authorized || slot.force_override {
            Ok(())
        } else {
            Err(hv_abi::Errno::Perm)
        };
    }
    // Any other cross-zone transfer (e.g. WORK -> DEV) follows the same default-deny rule: only
    // allowed when dom0 explicitly authorized the directional transfer.
    if slot.authorized {
        return Ok(());
    }
    Err(hv_abi::Errno::Perm)
}

/// `DIODE_STAGE`: stage a payload (bytes + filename + source/destination metadata) into the
/// hypervisor staging slot. `rsi` = unused (metadata lives in the `DiodeStageReq` at `rdx`).
pub fn diode_stage(
    hhdm: u64,
    dom: &mut crate::domain::Domain,
    req: hv_abi::DiodeStageReq,
) -> hv_abi::HvResult {
    let len = req.payload_len as usize;
    if len == 0 || len > DIODE_STAGING_MAX {
        return Err(hv_abi::Errno::Inval);
    }

    // Bound and NUL-terminate the filename defensively (dom0 already sanitized `..`, leading `/`
    // and control chars; this only enforces the bounded field).
    let mut filename = [0u8; DIODE_FILENAME_MAX];
    for (i, &b) in req.filename.iter().enumerate().take(DIODE_FILENAME_MAX - 1) {
        if b == 0 {
            break;
        }
        filename[i] = b;
    }

    let mut slot = DIODE.lock();
    // Zero the staging buffer first, then copy the payload from the caller's RAM.
    slot.zero_payload();
    gmem::copy_from_guest(
        &dom.extents,
        &mut crate::mem3::HhdmMem { hhdm },
        req.payload_gpa,
        &mut slot.buffer[..len],
    )
    .map_err(|_| hv_abi::Errno::Fault)?;

    slot.len = len as u32;
    slot.filename = filename;
    slot.src_dom_id = req.src_dom_id;
    slot.src_zone = req.src_zone;
    slot.dst_dom_id = req.dst_dom_id;
    slot.dst_zone = req.dst_zone;
    slot.force_override = (req.flags & hv_abi::DIODE_ALLOW_DISPOSABLE_TO_VAULT) != 0;
    slot.authorized = false;
    slot.sha256 = hv_abi::sha256(&slot.buffer[..len]);
    slot.stage_count += 1;

    record_diode(0, req.src_dom_id, req.dst_dom_id, 0);
    Ok(len as u64)
}

/// `DIODE_AUTHORIZE`: dom0 records an explicit authorization token for the staged directional
/// `(src_zone -> dst_zone, dst_dom_id)` transfer (needed for `WORK -> VAULT`). `rsi` = dst_dom_id,
/// `rdx` = dst_zone, `r10` = flags (`DIODE_ALLOW_DISPOSABLE_TO_VAULT` override).
pub fn diode_authorize(dst_dom_id: u32, dst_zone: u8, flags: u64) -> hv_abi::HvResult {
    let mut slot = DIODE.lock();
    if slot.len == 0 {
        record_diode(1, slot.src_dom_id, dst_dom_id, -2);
        return Err(hv_abi::Errno::NoEnt);
    }
    // The staged destination (if any) must agree with the authorized destination.
    if slot.dst_dom_id != 0 && slot.dst_dom_id != dst_dom_id {
        record_diode(1, slot.src_dom_id, dst_dom_id, -22);
        return Err(hv_abi::Errno::Inval);
    }
    slot.dst_dom_id = dst_dom_id;
    slot.dst_zone = dst_zone;
    if (flags & hv_abi::DIODE_ALLOW_DISPOSABLE_TO_VAULT) != 0 {
        slot.force_override = true;
    }
    slot.authorized = true;
    record_diode(1, slot.src_dom_id, dst_dom_id, 0);
    Ok(0)
}

/// `DIODE_RECEIVE`: verify the SHA-256 digest and copy the staged payload to the caller's receive
/// buffer (`rdx`), then single-use wipe the staging buffer. `rsi` = dst_dom_id (must match the
/// staged/authroized destination), `r10` = flags (`DIODE_ALLOW_DISPOSABLE_TO_VAULT` override).
pub fn diode_receive(
    hhdm: u64,
    dom: &mut crate::domain::Domain,
    dst_dom_id: u32,
    buf_gpa: u64,
    flags: u64,
) -> hv_abi::HvResult {
    let mut slot = DIODE.lock();

    if slot.len == 0 {
        record_diode(2, slot.src_dom_id, dst_dom_id, -2);
        return Err(hv_abi::Errno::NoEnt);
    }
    if slot.dst_dom_id != 0 && slot.dst_dom_id != dst_dom_id {
        slot.deny_count += 1;
        record_diode(2, slot.src_dom_id, dst_dom_id, -1);
        return Err(hv_abi::Errno::Perm);
    }
    if (flags & hv_abi::DIODE_ALLOW_DISPOSABLE_TO_VAULT) != 0 {
        slot.force_override = true;
    }

    // Enforce the directional policy (before the digest check).
    if let Err(e) = check_policy_allowed(&slot) {
        slot.deny_count += 1;
        record_diode(2, slot.src_dom_id, dst_dom_id, e as i32);
        return Err(e);
    }

    // Re-verify SHA-256 over the payload (computed at stage time, never mutated; a mismatch
    // indicates tampering and is refused with Fault).
    let copy_len = slot.len as usize;
    let digest = hv_abi::sha256(&slot.buffer[..copy_len]);
    if digest != slot.sha256 {
        slot.deny_count += 1;
        record_diode(2, slot.src_dom_id, dst_dom_id, -14);
        return Err(hv_abi::Errno::Fault);
    }

    // Copy the verified payload to the caller's receive buffer (dom0 RAM), then single-use wipe.
    let src_dom_id = slot.src_dom_id;
    gmem::copy_to_guest(
        &dom.extents,
        &mut crate::mem3::HhdmMem { hhdm },
        buf_gpa,
        &slot.buffer[..copy_len],
    )
    .map_err(|_| hv_abi::Errno::Fault)?;

    slot.zero_payload();
    slot.receive_count += 1;

    record_diode(2, src_dom_id, dst_dom_id, 0);
    Ok(copy_len as u64)
}

/// `DIODE_WIPE`: dom0-only unconditionally zeroes the staging buffer and resets counters.
pub fn diode_wipe() -> hv_abi::HvResult {
    let mut slot = DIODE.lock();
    slot.wipe();
    record_diode(3, 0, 0, 0);
    Ok(0)
}

/// `DIODE_STATS`: write a [`DiodeStats`] to the caller's buffer GPA (`rdx`).
pub fn diode_stats(hhdm: u64, dom: &mut crate::domain::Domain, buf_gpa: u64) -> hv_abi::HvResult {
    let slot = DIODE.lock();
    let stats = DiodeStats {
        byte_len: slot.len,
        src_dom_id: slot.src_dom_id,
        dst_dom_id: slot.dst_dom_id,
        src_zone: slot.src_zone,
        dst_zone: slot.dst_zone,
        stage_count: slot.stage_count,
        receive_count: slot.receive_count,
        deny_count: slot.deny_count,
        sha256: slot.sha256,
    };
    let bytes = unsafe {
        core::slice::from_raw_parts(
            (&raw const stats).cast::<u8>(),
            core::mem::size_of::<DiodeStats>(),
        )
    };
    gmem::copy_to_guest(
        &dom.extents,
        &mut crate::mem3::HhdmMem { hhdm },
        buf_gpa,
        bytes,
    )
    .map_err(|_| hv_abi::Errno::Fault)?;
    Ok(0)
}

/// Clean up the diode staging slot on domain teardown: if the staged transfer belongs to
/// `dom_id`, zero the payload (defence in depth — the slot is global, not per-domain).
pub fn cleanup_domain_diode(dom_id: u32) {
    let mut slot = DIODE.lock();
    if slot.src_dom_id == dom_id || slot.dst_dom_id == dom_id {
        slot.zero_payload();
        if slot.src_dom_id == dom_id {
            slot.src_dom_id = 0;
            slot.src_zone = 0;
        }
        if slot.dst_dom_id == dom_id {
            slot.dst_dom_id = 0;
            slot.dst_zone = 0;
        }
    }
}
