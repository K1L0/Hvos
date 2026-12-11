//! Cyber-Druid compositor HUD & top-bar telemetry renderer for dom0 (card 34.0).
//!
//! Queries live host physical memory via `Hc::SysInfo`, inspects the focused tab's vCPU count
//! and `SND_ATTACH` audio state, packs the telemetry into `hv_abi::TabBarReq`, and dispatches
//! `Hc::DomSetFocus(FOCUS_DRAW_TABS)` to paint the `32px` Cyber-Druid top bar.
#![allow(dead_code)]

use hv_abi::{FOCUS_DRAW_TABS, Hc, SysInfo, TabBarReq};

use crate::hc;
use crate::tabs::TabManager;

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
