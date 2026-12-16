//! Cyber-Druid compositor HUD & top-bar telemetry renderer for dom0 (card 34.0).
//!
//! Queries live host physical memory via `Hc::SysInfo`, inspects the focused tab's vCPU count
//! and `SND_ATTACH` audio state, packs the telemetry into `hv_abi::TabBarReq`, and dispatches
//! `Hc::DomSetFocus(FOCUS_DRAW_TABS)` to paint the `32px` Cyber-Druid top bar.
#![allow(dead_code)]

use hv_abi::{
    DirtyBounds, FOCUS_BLIT_RECT, FOCUS_BLIT_SURFACE, FOCUS_DRAW_LAUNCHER, FOCUS_DRAW_TABS,
    FOCUS_PERF_STATS, FOCUS_TAKE_DIRTY_RECT, FocusBlitRect, Hc, PerfStats, SysInfo, TabBarReq,
};

use crate::hc;
use crate::tabs::TabManager;

/// Issue a 3-argument hypercall (`rax = n, rdi = a0, rsi = a1, rdx = a2`).
fn hc3(n: Hc, a0: u64, a1: u64, a2: u64) -> i64 {
    let mut rax = n as u64;
    // SAFETY: VMMCALL follows the hv-abi hypercall convention (docs/ABI.md).
    unsafe {
        core::arch::asm!(
            "vmmcall",
            inout("rax") rax,
            in("rdi") a0,
            in("rsi") a1,
            in("rdx") a2,
            in("r10") 0u64,
            in("r8") 0u64,
            options(nostack)
        );
    }
    rax as i64
}

/// Live Cyber-Druid HUD telemetry snapshot rendered on the right side of the top `32px` bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudSnapshot {
    pub active_vcpus: u8,
    pub free_ram_mib: u16,
    pub audio_on: bool,
}

impl HudSnapshot {
    pub const fn audio_label(self) -> &'static str {
        if self.audio_on { "SND:ON" } else { "SND:MUTE" }
    }
}

/// Query free physical host memory in MiB via `Hc::SysInfo` using `sysinfo_gpa`.
pub fn query_free_ram_mib(sysinfo_gpa: u64) -> u16 {
    if hc(Hc::SysInfo, sysinfo_gpa, 0) < 0 {
        return 0;
    }
    // SAFETY: `sysinfo_gpa` is identity-mapped dom0 RAM populated by `Hc::SysInfo`.
    let si = unsafe { core::ptr::read_volatile(sysinfo_gpa as *const SysInfo) };
    let mib = (si.pool_free_pages.saturating_mul(4)) / 1024;
    mib.min(u16::MAX as u64) as u16
}

/// Capture the current HUD telemetry snapshot for `tm`.
pub fn hud_snapshot(tm: &TabManager, sysinfo_gpa: u64) -> HudSnapshot {
    let free_ram_mib = query_free_ram_mib(sysinfo_gpa);
    let (active_vcpus, audio_on) = match tm.active_tab() {
        Some(t) => (t.vcpus.min(u8::MAX as u32) as u8, t.has_audio),
        None => (0, false),
    };
    HudSnapshot {
        active_vcpus,
        free_ram_mib,
        audio_on,
    }
}

/// Render the `32px` Cyber-Druid multi-tab top bar with live right-aligned telemetry HUD via
/// `Hc::DomSetFocus(FOCUS_DRAW_TABS)`. Returns `(pixels_written, HudSnapshot)` or raw errno.
pub fn draw_tab_bar_hud(
    tm: &TabManager,
    tabbar_gpa: u64,
    sysinfo_gpa: u64,
) -> Result<(u64, HudSnapshot), i64> {
    let snap = hud_snapshot(tm, sysinfo_gpa);
    let req = tm.build_bar_req_with_hud(Some(snap.free_ram_mib));
    // SAFETY: `tabbar_gpa` is identity-mapped dom0 RAM reserved for `TabBarReq`.
    unsafe { core::ptr::write_volatile(tabbar_gpa as *mut TabBarReq, req) };
    let r = hc(Hc::DomSetFocus, tabbar_gpa, FOCUS_DRAW_TABS);
    if r == hv_abi::Errno::NoEnt as i64 {
        return Ok((0, snap));
    }
    if r < 0 {
        return Err(r);
    }
    Ok((r as u64, snap))
}

/// Render the `32px` Cyber-Druid multi-tab top bar with live telemetry HUD and compartment
/// status badges (`NET`/`FW`/`VPN`/`USB`/`CRYPT`, card 45.2).
pub fn draw_tab_bar_hud_comp(
    tm: &TabManager,
    tabbar_gpa: u64,
    sysinfo_gpa: u64,
    comp: crate::topbar::CompBadges,
    audio_muted: bool,
) -> Result<(u64, HudSnapshot), i64> {
    let mut snap = hud_snapshot(tm, sysinfo_gpa);
    if audio_muted {
        snap.audio_on = false;
    }
    let req = tm.build_bar_req_with_comp(snap.free_ram_mib, audio_muted, comp);
    // SAFETY: `tabbar_gpa` is identity-mapped dom0 RAM reserved for `TabBarReq`.
    unsafe { core::ptr::write_volatile(tabbar_gpa as *mut TabBarReq, req) };
    let r = hc(Hc::DomSetFocus, tabbar_gpa, FOCUS_DRAW_TABS);
    if r == hv_abi::Errno::NoEnt as i64 {
        return Ok((0, snap));
    }
    if r < 0 {
        return Err(r);
    }
    Ok((r as u64, snap))
}

/// Explicitly blit a domain's accumulated dirty bounding box (or full viewport when
/// `force_full == true`) to the host framebuffer via `FOCUS_BLIT_SURFACE` (card 34.1).
pub fn blit_surface(dom_id: u32, force_full: bool) -> Result<u64, i64> {
    let r = hc3(
        Hc::DomSetFocus,
        u64::from(dom_id),
        FOCUS_BLIT_SURFACE,
        u64::from(force_full),
    );
    if r < 0 {
        return Err(r);
    }
    Ok(r as u64)
}

/// Consume `dom_id`'s pending guest damage rectangle via `FOCUS_TAKE_DIRTY_RECT` (card 42.1).
/// `bounds_gpa` is dom0 staging for the 24-byte `DirtyBounds`; `w == 0` means nothing pending.
pub fn take_dirty_rect(dom_id: u32, bounds_gpa: u64) -> Result<DirtyBounds, i64> {
    let r = hc3(
        Hc::DomSetFocus,
        u64::from(dom_id),
        FOCUS_TAKE_DIRTY_RECT,
        bounds_gpa,
    );
    if r < 0 {
        return Err(r);
    }
    // SAFETY: `bounds_gpa` is identity-mapped dom0 RAM populated by `FOCUS_TAKE_DIRTY_RECT`.
    Ok(unsafe { core::ptr::read_volatile(bounds_gpa as *const DirtyBounds) })
}

/// Blit exactly `req`'s 1:1 sub-rectangle via `FOCUS_BLIT_RECT` (card 42.1). `req_gpa` is dom0
/// staging the kernel may read; the kernel clips to the guest scanout and framebuffer.
pub fn blit_rect(req: &FocusBlitRect, req_gpa: u64) -> Result<u64, i64> {
    // SAFETY: `req_gpa` is identity-mapped dom0 RAM reserved for `FocusBlitRect`.
    unsafe { core::ptr::write_volatile(req_gpa as *mut FocusBlitRect, *req) };
    let r = hc3(Hc::DomSetFocus, req_gpa, FOCUS_BLIT_RECT, 0);
    if r < 0 {
        return Err(r);
    }
    Ok(r as u64)
}

/// Query per-domain dirty-rect blit and fast-path VMEXIT counters via `FOCUS_PERF_STATS`
/// (card 34.1).
pub fn query_perf_stats(dom_id: u32, perf_gpa: u64) -> Result<PerfStats, i64> {
    let r = hc3(
        Hc::DomSetFocus,
        u64::from(dom_id),
        FOCUS_PERF_STATS,
        perf_gpa,
    );
    if r < 0 {
        return Err(r);
    }
    // SAFETY: `perf_gpa` is identity-mapped dom0 RAM populated by `FOCUS_PERF_STATS`.
    Ok(unsafe { core::ptr::read_volatile(perf_gpa as *const PerfStats) })
}

/// Render the centered Cyber-Druid `[+ TAB]` launcher modal overlay via `FOCUS_DRAW_LAUNCHER`
/// (card 34.2). Returns pixels written.
pub fn draw_tab_launcher(selected: Option<usize>) -> Result<u64, i64> {
    let arg = match selected {
        Some(i) if i <= 3 => i as u64,
        _ => u64::MAX,
    };
    let r = hc(Hc::DomSetFocus, arg, FOCUS_DRAW_LAUNCHER);
    if r == hv_abi::Errno::NoEnt as i64 {
        return Ok(0);
    }
    if r < 0 {
        return Err(r);
    }
    Ok(r as u64)
}
