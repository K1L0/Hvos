//! Hypervisor global clipboard staging buffer & trust-zone policy engine (card 37.0).
//!
//! Fixed-size, heap-free (`no_std`) staging buffers protected by spinlock;
//! zero memory explicitly (`write_volatile` / `fill(0)`) on wipe or consumption.
//! Enforces directional trust-zone ACLs and cleans up per-domain slots on teardown.

use crate::smp::IrqSpinLock;

use gmem;
use hv_abi::{
    CLIP_OP_COPY, CLIP_OP_LATCH, CLIP_OP_PASTE, CLIP_OP_WIPE, CLIPBOARD_STAGING_MAX,
    ClipboardStats, ClipboardToken, TRACE_CLIPBOARD, TrustZone,
};

/// Maximum number of live domains (matches `domain::MAX_LIVE_DOMAINS`).
const MAX_DOMAINS: usize = 8;

/// Per-domain clipboard staging slot.
#[repr(C)]
struct DomainClipboardSlot {
    /// Staging buffer for COPY operations (domain-private).
    buffer: [u8; CLIPBOARD_STAGING_MAX],
    /// Current valid byte length in `buffer`.
    len: u32,
    /// Trust zone of the domain that owns this slot.
    zone: u8,
    /// Domain ID that owns this slot (0 = unused).
    dom_id: u32,
    /// Whether this slot has been latched to global clipboard.
    latched: bool,
}

// SAFETY: Each domain's slot is protected by the global clipboard lock.
unsafe impl Sync for DomainClipboardSlot {}

impl DomainClipboardSlot {
    const fn new() -> Self {
        Self {
            buffer: [0u8; CLIPBOARD_STAGING_MAX],
            len: 0,
            zone: 0,
            dom_id: 0,
            latched: false,
        }
    }

    /// Zero the buffer explicitly using volatile writes.
    fn zero_buffer(&mut self) {
        // SAFETY: We own the buffer and are zeroing it for security.
        unsafe {
            core::ptr::write_volatile(self.buffer.as_mut_ptr(), 0u8);
            core::ptr::write_bytes(
                self.buffer.as_mut_ptr().add(1),
                0,
                CLIPBOARD_STAGING_MAX - 1,
            );
        }
        self.len = 0;
    }
}

/// Global clipboard state.
struct GlobalClipboard {
    /// The global clipboard buffer (populated by LATCH, consumed by PASTE).
    buffer: [u8; CLIPBOARD_STAGING_MAX],
    /// Current valid byte length.
    len: u32,
    /// Source domain ID of the latched content.
    src_dom_id: u32,
    /// Source trust zone of the latched content.
    src_zone: u8,
    /// Latch count (successful latches).
    latch_count: u32,
    /// Paste count (successful pastes).
    paste_count: u32,
    /// Denied paste attempt count.
    deny_count: u32,
    /// Single-use paste token for (src_zone -> dst_zone).
    token: Option<ClipboardToken>,
}

// SAFETY: Protected by `CLIPBOARD_LOCK`.
unsafe impl Sync for GlobalClipboard {}

impl GlobalClipboard {
    const fn new() -> Self {
        Self {
            buffer: [0u8; CLIPBOARD_STAGING_MAX],
            len: 0,
            src_dom_id: 0,
            src_zone: 0,
            latch_count: 0,
            paste_count: 0,
            deny_count: 0,
            token: None,
        }
    }

    /// Zero the global buffer explicitly.
    fn zero_buffer(&mut self) {
        // SAFETY: We own the buffer and are zeroing it for security.
        unsafe {
            core::ptr::write_volatile(self.buffer.as_mut_ptr(), 0u8);
            core::ptr::write_bytes(
                self.buffer.as_mut_ptr().add(1),
                0,
                CLIPBOARD_STAGING_MAX - 1,
            );
        }
        self.len = 0;
        self.src_dom_id = 0;
        self.src_zone = 0;
    }

    /// Check if a paste from `src_zone` to `dst_zone` is allowed.
    /// Returns true if allowed, false if denied.
    ///
    /// Policy (card 37.0):
    /// - Same zone always allowed.
    /// - WORK <-> VAULT (upgrade/downgrade) allowed.
    /// - DISPOSABLE -> VAULT requires the explicit `CLIPBOARD_ALLOW_DOWNGRADE_UPGRADE` override.
    /// - Any other cross-zone paste (including DISPOSABLE -> WORK/DEV, and any paste of an
    ///   untrusted source into a higher-goal zone) is denied by default.
    fn check_paste_allowed(&self, src_zone: u8, dst_zone: u8, override_flag: bool) -> bool {
        // Same zone always allowed.
        if src_zone == dst_zone {
            return true;
        }

        // WORK <-> VAULT is allowed (upgrade from WORK and downgrade from VAULT).
        let both_backbone = (src_zone == TrustZone::Work as u8
            || src_zone == TrustZone::Vault as u8)
            && (dst_zone == TrustZone::Work as u8 || dst_zone == TrustZone::Vault as u8);
        if both_backbone {
            return true;
        }

        // DISPOSABLE -> VAULT requires the explicit override flag.
        if src_zone == TrustZone::Disposable as u8 && dst_zone == TrustZone::Vault as u8 {
            return override_flag;
        }

        // DEV is treated like WORK for backbone moves into VAULT.
        if src_zone == TrustZone::Dev as u8 && dst_zone == TrustZone::Vault as u8 {
            return true;
        }

        // Everything else is denied by default.
        false
    }
}

/// Per-domain clipboard slots array.
static DOMAIN_SLOTS: [IrqSpinLock<DomainClipboardSlot>; MAX_DOMAINS] =
    [const { IrqSpinLock::new(DomainClipboardSlot::new()) }; MAX_DOMAINS];

/// Global clipboard state.
static GLOBAL_CLIPBOARD: IrqSpinLock<GlobalClipboard> = IrqSpinLock::new(GlobalClipboard::new());

/// Record a clipboard trace event.
fn record_clipboard(op: u16, src_dom_id: u16, dst_dom_id: u16, result: i32) {
    crate::trace::record(
        src_dom_id,
        0, // vcpu_id
        TRACE_CLIPBOARD,
        op,
        src_dom_id as u32,
        (dst_dom_id as u32) | ((result as u32) << 16),
    );
}

/// Get the slot index for a domain ID (simple modulo mapping).
fn slot_index(dom_id: u32) -> usize {
    (dom_id as usize) % MAX_DOMAINS
}

/// `CLIP_OP_COPY`: Stage payload into domain-private staging slot.
/// `rdi` = op, `rsi` = src_dom_id, `rdx` = buffer GPA, `r10` = len.
pub fn clipboard_copy(
    hhdm: u64,
    dom: &mut crate::domain::Domain,
    src_dom_id: u32,
    buf_gpa: u64,
    len: u32,
) -> hv_abi::HvResult {
    if len as usize > CLIPBOARD_STAGING_MAX {
        return Err(hv_abi::Errno::Inval);
    }

    let idx = slot_index(src_dom_id);
    let mut slot = DOMAIN_SLOTS[idx].lock();

    // Verify the slot belongs to the source domain (or is unused).
    if slot.dom_id != 0 && slot.dom_id != src_dom_id {
        record_clipboard(CLIP_OP_COPY as u16, src_dom_id as u16, 0, -1);
        return Err(hv_abi::Errno::Perm);
    }

    // Zero the slot buffer first, then copy directly from guest memory into the static slot
    // (avoids allocating a 64 KiB array on the kernel stack).
    let len_usize = len as usize;
    slot.zero_buffer();
    if let Err(_) = gmem::copy_from_guest(
        &dom.extents,
        &mut crate::mem3::HhdmMem { hhdm },
        buf_gpa,
        &mut slot.buffer[..len_usize],
    ) {
        slot.zero_buffer();
        return Err(hv_abi::Errno::Fault);
    }
    slot.len = len;
    slot.dom_id = src_dom_id;
    // Zone is determined by domain caps or trust zone; for now default to Work (0).
    // In a full implementation, we'd read the domain's trust zone from its caps.
    slot.zone = TrustZone::Work as u8;
    slot.latched = false;

    record_clipboard(CLIP_OP_COPY as u16, src_dom_id as u16, 0, 0);
    Ok(len as u64)
}

/// `CLIP_OP_LATCH`: dom0-only promotes a source domain's staged buffer into the global clipboard slot.
/// `rdi` = op, `rsi` = src_dom_id, `rdx` = src_zone (u8), `r10` = flags.
pub fn clipboard_latch(src_dom_id: u32, src_zone: u8, _flags: u64) -> hv_abi::HvResult {
    let idx = slot_index(src_dom_id);
    let slot = DOMAIN_SLOTS[idx].lock();

    if slot.dom_id != src_dom_id || slot.len == 0 {
        record_clipboard(CLIP_OP_LATCH as u16, src_dom_id as u16, 0, -2);
        return Err(hv_abi::Errno::NoEnt);
    }

    // Copy to global clipboard.
    let mut global = GLOBAL_CLIPBOARD.lock();
    global.buffer[..slot.len as usize].copy_from_slice(&slot.buffer[..slot.len as usize]);
    global.len = slot.len;
    global.src_dom_id = src_dom_id;
    global.src_zone = src_zone;
    global.latch_count += 1;
    global.token = None; // Invalidate any existing token on new latch.

    // Mark the source slot as latched.
    drop(slot);
    let mut slot = DOMAIN_SLOTS[idx].lock();
    slot.latched = true;

    record_clipboard(CLIP_OP_LATCH as u16, src_dom_id as u16, 0, 0);
    Ok(0)
}

/// `CLIP_OP_PASTE`: Copies global clipboard into target domain's receive buffer
/// only if allowed by trust-zone policy. Clears global buffer on consumption unless
/// `keep_latched` (`CLIP_PASTE_KEEP`, Batch 53) is set.
/// `rdi` = op, `rsi` = dst_dom_id, `rdx` = buffer GPA,
/// `r10` = len (max, low 32 bits) | (dst_zone << 40) | (override << 48) | (keep_latched << 49).
#[allow(clippy::too_many_arguments)]
pub fn clipboard_paste(
    hhdm: u64,
    dom: &mut crate::domain::Domain,
    dst_dom_id: u32,
    buf_gpa: u64,
    max_len: u32,
    dst_zone: u8,
    override_flag: bool,
    keep_latched: bool,
) -> hv_abi::HvResult {
    let mut global = GLOBAL_CLIPBOARD.lock();

    if global.len == 0 {
        global.deny_count += 1;
        record_clipboard(
            CLIP_OP_PASTE as u16,
            global.src_dom_id as u16,
            dst_dom_id as u16,
            -2,
        );
        return Err(hv_abi::Errno::NoEnt);
    }

    if global.len > max_len || (global.len as usize) > CLIPBOARD_STAGING_MAX {
        global.deny_count += 1;
        record_clipboard(
            CLIP_OP_PASTE as u16,
            global.src_dom_id as u16,
            dst_dom_id as u16,
            -22,
        );
        return Err(hv_abi::Errno::Inval);
    }

    let src_zone = global.src_zone;

    // Check policy.
    if !global.check_paste_allowed(src_zone, dst_zone, override_flag) {
        global.deny_count += 1;
        record_clipboard(
            CLIP_OP_PASTE as u16,
            global.src_dom_id as u16,
            dst_dom_id as u16,
            -1,
        );
        return Err(hv_abi::Errno::Perm);
    }

    // Check token if present (single-use).
    if let Some(token) = global.token {
        if token.used != 0
            || token.src_zone != src_zone
            || token.dst_zone != dst_zone
            || token.dst_dom_id != dst_dom_id
        {
            global.deny_count += 1;
            record_clipboard(
                CLIP_OP_PASTE as u16,
                global.src_dom_id as u16,
                dst_dom_id as u16,
                -1,
            );
            return Err(hv_abi::Errno::Perm);
        }
    }

    // Copy to guest.
    let copy_len = global.len.min(max_len);
    gmem::copy_to_guest(
        &dom.extents,
        &mut crate::mem3::HhdmMem { hhdm },
        buf_gpa,
        &global.buffer[..copy_len as usize],
    )
    .map_err(|_| hv_abi::Errno::Fault)?;

    // Consume unless `keep_latched` (`CLIP_PASTE_KEEP`) is requested for multi-tab pastes.
    let src_dom_id = global.src_dom_id;
    if !keep_latched {
        global.zero_buffer();
    }
    global.paste_count += 1;
    global.token = None; // Single-use token consumed.

    record_clipboard(
        CLIP_OP_PASTE as u16,
        src_dom_id as u16,
        dst_dom_id as u16,
        0,
    );
    Ok(copy_len as u64)
}

/// `CLIP_OP_WIPE`: dom0-only zeroes the global clipboard slot, all per-domain staging slots,
/// and every live domain's vsock `clip_out`/`clip_in` buffers (Batch 53), while preserving
/// session `latch_count`/`paste_count`/`deny_count` telemetry for `clipboard status`.
pub fn clipboard_wipe(hhdm: u64) -> hv_abi::HvResult {
    // Zero global clipboard (preserving cumulative audit counters).
    {
        let mut global = GLOBAL_CLIPBOARD.lock();
        global.zero_buffer();
        global.token = None;
    }

    // Zero all per-domain slots.
    for slot_lock in DOMAIN_SLOTS.iter() {
        let mut slot = slot_lock.lock();
        slot.zero_buffer();
        slot.dom_id = 0;
        slot.zone = 0;
        slot.latched = false;
    }

    // Zero per-domain vsock clipboard buffers and notify any parked guest X11 bridge (`WIPE\n`).
    {
        let mut t = crate::domain::TABLE.lock();
        for d in t.doms.iter_mut() {
            d.virtio.vsock.clear_clip_buffers();
            let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
            let (_, raise) = d.virtio.vsock.notify_clip_cmd(b"WIPE\n", &ram);
            if raise {
                d.raise_gsi(hhdm, crate::pci::VSOCK_GSI);
                d.halted = false;
            }
        }
    }

    record_clipboard(CLIP_OP_WIPE as u16, 0, 0, 0);
    Ok(0)
}

/// `CLIP_OP_STATS`: Returns clipboard statistics.
/// `rdi` = op, `rsi` = ignored, `rdx` = buffer GPA for ClipboardStats, `r10` = ignored.
pub fn clipboard_stats(
    hhdm: u64,
    dom: &mut crate::domain::Domain,
    buf_gpa: u64,
) -> hv_abi::HvResult {
    let global = GLOBAL_CLIPBOARD.lock();
    let stats = ClipboardStats {
        byte_len: global.len,
        src_dom_id: global.src_dom_id,
        src_zone: global.src_zone,
        latch_count: global.latch_count,
        paste_count: global.paste_count,
        deny_count: global.deny_count,
        _pad: [0; 24],
    };

    gmem::copy_to_guest(
        &dom.extents,
        &mut crate::mem3::HhdmMem { hhdm },
        buf_gpa,
        // SAFETY: ClipboardStats is repr(C) plain data.
        unsafe {
            core::slice::from_raw_parts(
                (&raw const stats).cast::<u8>(),
                core::mem::size_of::<ClipboardStats>(),
            )
        },
    )
    .map_err(|_| hv_abi::Errno::Fault)?;

    Ok(0)
}

/// Grant a single-use paste token for (src_zone -> dst_zone).
/// Called by dom0 policy engine after user approval.
pub fn clipboard_grant_token(src_zone: u8, dst_zone: u8, src_dom_id: u32, dst_dom_id: u32) {
    let mut global = GLOBAL_CLIPBOARD.lock();
    global.token = Some(ClipboardToken {
        src_zone,
        dst_zone,
        used: 0,
        _pad: 0,
        src_dom_id,
        dst_dom_id,
    });
}

/// Clean up per-domain clipboard slot on domain teardown.
pub fn cleanup_domain_clipboard(dom_id: u32) {
    let idx = slot_index(dom_id);
    let mut slot = DOMAIN_SLOTS[idx].lock();
    if slot.dom_id == dom_id {
        slot.zero_buffer();
        slot.dom_id = 0;
        slot.zone = 0;
        slot.latched = false;
    }
}

/// Mark a paste token as used (called after successful paste).
fn mark_token_used() {
    let mut global = GLOBAL_CLIPBOARD.lock();
    if let Some(token) = global.token.as_mut() {
        token.used = 1;
    }
}
