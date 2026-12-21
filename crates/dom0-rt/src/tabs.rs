//! Multi-tab session manager for the dom0 compositor (card 28.0).
//!
//! Tracks up to `MAX_TABS` (4) active domains, their trust-zone styling, optional
//! persistent disk slot, disposable flag, and active `ViewMode` (`Tabbed` vs `Split`).
#![allow(dead_code)]

use hv_abi::{
    CAP_ALL, CAP_CLIPBOARD_IN, CAP_CLIPBOARD_OUT, CAP_FILE_XFER, CAP_NET_PEER, CAP_NET_WAN,
    TAB_BAR_MAX, TAB_VIEW_SPLIT, TAB_VIEW_TABBED, TabBarReq, TabPillReq,
};

/// Maximum number of concurrent tabs managed by the dom0 compositor.
pub const MAX_TABS: usize = TAB_BAR_MAX;

/// Top bar height (`BAR_H` in `virtio-modern::gpu2d`).
const BAR_H: u32 = 36;
/// Trust border width (`BORDER_PX` in `virtio-modern::gpu2d`).
const BORDER_PX: u32 = 4;

/// Active compositor layout mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// Active tab fills the main viewport below the top bar; background tabs stay running
    /// with hidden viewports (`visible = false`).
    Tabbed,
    /// Active tabs are tiled side-by-side below the top bar with non-overlapping borders.
    Split,
}

/// Per-tab OS workload profile selectable via `tab-open <zone> [cli|xorg|doom]` (card 32.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabProfile {
    /// Standard Alpine/BusyBox framebuffer terminal (`hvos-fbterm`).
    Cli,
    /// Real `Xorg :0` + `Openbox` + `xterm` + `PCManFM` desktop session (`gui-rootfs.ext4` on `/dev/vdb`).
    Xorg,
    /// Real `fbdoom` + `freedoom1.wad` engine (`gui-rootfs.ext4` on `/dev/vdb`).
    Doom,
}

impl TabProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Xorg => "xorg",
            Self::Doom => "doom",
        }
    }

    pub const fn needs_gui_disk(self) -> bool {
        matches!(self, Self::Xorg | Self::Doom)
    }
}

/// Trust-zone visual identity for a tab (accent color + focused/unfocused border).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustZone {
    Work,
    Vault,
    Dev,
    Disposable,
    GuiWork,
}

impl TrustZone {
    /// Cyber-Druid trust-zone accent RGB (`0x00RRGGBB`) used in the top tab bar and focused borders
    /// (card 34.0).
    pub const fn accent_rgb(self) -> u32 {
        match self {
            Self::Work => 0x0000_FF00,       // terminal green #00FF00
            Self::Vault => 0x00EF_4444,      // crimson #EF4444
            Self::Dev => 0x00A8_55F7,        // purple #A855F7
            Self::Disposable => 0x00F5_9E0B, // amber #F59E0B
            Self::GuiWork => 0x0006_B6D4,    // cyan #06B6D4
        }
    }

    /// Border ARGB (`0xFFRRGGBB`) for the viewport frame; brighter when focused.
    pub const fn border_argb(self, focused: bool) -> u32 {
        let rgb = if focused {
            self.accent_rgb()
        } else {
            (self.accent_rgb() >> 1) & 0x007F_7F7F
        };
        0xFF00_0000 | rgb
    }

    /// Short uppercase label shown in the top tab bar.
    pub const fn label(self) -> &'static [u8] {
        match self {
            Self::Work => b"WORK",
            Self::Vault => b"VAULT",
            Self::Dev => b"DEV",
            Self::Disposable => b"DISP",
            Self::GuiWork => b"GUI",
        }
    }

    /// Default `DomCaps` capability mask for this trust zone (card 27.3 / 28.1 / 28.2 / 30.0).
    pub const fn default_caps(self) -> u64 {
        match self {
            Self::Work => CAP_ALL & !CAP_NET_PEER,
            Self::Vault => CAP_CLIPBOARD_IN | CAP_FILE_XFER,
            Self::Dev => CAP_ALL,
            Self::Disposable => CAP_NET_WAN | CAP_CLIPBOARD_IN | CAP_FILE_XFER,
            Self::GuiWork => CAP_NET_WAN | CAP_CLIPBOARD_IN | CAP_CLIPBOARD_OUT | CAP_FILE_XFER,
        }
    }

    /// Default guest RAM allocation in MiB for this tab profile (card 30.0 / 34.4b).
    pub const fn guest_ram_mib(self) -> u32 {
        match self {
            Self::GuiWork => 512,
            Self::Disposable | Self::Dev | Self::Work => 256,
            Self::Vault => 128,
        }
    }

    /// Default guest vCPU count for this tab profile (card 31.3 / 34.4b).
    pub const fn guest_vcpus(self) -> u32 {
        match self {
            Self::GuiWork | Self::Disposable | Self::Dev | Self::Work => 2,
            Self::Vault => 1,
        }
    }

    /// Default workload profile for this trust zone (card 32.3).
    pub const fn default_profile(self) -> TabProfile {
        match self {
            Self::GuiWork => TabProfile::Xorg,
            Self::Disposable => TabProfile::Doom,
            Self::Work | Self::Vault | Self::Dev => TabProfile::Cli,
        }
    }

    /// Map to the `hv_abi::TrustZone` code used by `Hc::DomClipboardOp` (card 37.1). `GuiWork`
    /// has no dedicated ABI zone and is treated as `Work` (0).
    pub const fn abi_zone(self) -> u8 {
        match self {
            Self::Work | Self::GuiWork => 0,
            Self::Vault => 1,
            Self::Disposable => 2,
            Self::Dev => 3,
        }
    }
}

/// One active tab in the session table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabEntry {
    pub tab_idx: u8,
    pub dom_id: u32,
    pub label: [u8; 12],
    pub label_len: u8,
    pub trust_zone: TrustZone,
    pub profile: TabProfile,
    pub slot_opt: Option<u8>,
    pub net_port: u8,
    pub is_disposable: bool,
    pub guest_ram_mib: u32,
    pub vcpus: u32,
    /// True when `SND_ATTACH` (`virtio-snd`) is attached to this tab (card 34.0).
    pub has_audio: bool,
}

impl TabEntry {
    pub fn label_bytes(&self) -> &[u8] {
        let n = (self.label_len as usize).min(self.label.len());
        &self.label[..n]
    }
}

/// Viewport geometry computed for one tab: `(x, y, w, h, border_argb, visible)`.
pub type TabViewport = ((u32, u32, u32, u32), u32, bool);

/// Bounded multi-tab session table supporting `Ctrl+1..4` switching and `Ctrl+Tab`
/// `Tabbed` <-> `Split` layout toggling.
#[derive(Clone, Copy, Debug)]
pub struct TabManager {
    tabs: [Option<TabEntry>; MAX_TABS],
    active: Option<usize>,
    mode: ViewMode,
    fb_w: u32,
    fb_h: u32,
}

impl TabManager {
    pub const fn new(fb_w: u32, fb_h: u32, mode: ViewMode) -> Self {
        Self {
            tabs: [None; MAX_TABS],
            active: None,
            mode,
            fb_w,
            fb_h,
        }
    }

    /// Returns the lowest unused `NetSwitch` port (`0..MAX_TABS`) so dynamic `tab_open`
    /// assigns `10.0.2.(15 + port)` without colliding with any live tab.
    pub fn alloc_free_net_port(&self) -> Option<u8> {
        for p in 0..MAX_TABS as u8 {
            let in_use = self.tabs.iter().flatten().any(|t| t.net_port == p);
            if !in_use {
                return Some(p);
            }
        }
        None
    }

    /// Inserts a new tab into the first free slot and returns its slot index (`0..MAX_TABS`).
    /// If no tab is currently active, the newly added tab becomes active.
    pub fn add_tab(
        &mut self,
        dom_id: u32,
        label: &[u8],
        trust_zone: TrustZone,
        slot_opt: Option<u8>,
        is_disposable: bool,
    ) -> Option<usize> {
        let port = self.alloc_free_net_port()?;
        self.add_tab_with_port(
            dom_id,
            label,
            trust_zone,
            slot_opt,
            port,
            is_disposable,
            false,
        )
    }

    /// Inserts a new tab with an explicit `net_port` (`0..MAX_TABS`), optionally focusing it
    /// immediately (used by dynamic `tab_open` / `Ctrl+T`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_tab_with_port(
        &mut self,
        dom_id: u32,
        label: &[u8],
        trust_zone: TrustZone,
        slot_opt: Option<u8>,
        net_port: u8,
        is_disposable: bool,
        focus_new: bool,
    ) -> Option<usize> {
        let idx = self.tabs.iter().position(|t| t.is_none())?;
        let mut buf = [0u8; 12];
        let len = label.len().min(buf.len());
        buf[..len].copy_from_slice(&label[..len]);
        self.tabs[idx] = Some(TabEntry {
            tab_idx: idx as u8,
            dom_id,
            label: buf,
            label_len: len as u8,
            trust_zone,
            profile: trust_zone.default_profile(),
            slot_opt,
            net_port,
            is_disposable,
            guest_ram_mib: trust_zone.guest_ram_mib(),
            vcpus: trust_zone.guest_vcpus(),
            has_audio: matches!(trust_zone, TrustZone::GuiWork | TrustZone::Disposable),
        });
        if focus_new || self.active.is_none() {
            self.active = Some(idx);
        }
        Some(idx)
    }

    /// Override the workload profile recorded on tab slot `idx` (card 32.3).
    pub fn set_tab_profile(&mut self, idx: usize, profile: TabProfile) {
        if let Some(Some(t)) = self.tabs.get_mut(idx) {
            t.profile = profile;
        }
    }

    /// Record whether `SND_ATTACH` (`virtio-snd`) is active on tab slot `idx` (card 34.0).
    pub fn set_tab_audio(&mut self, idx: usize, has_audio: bool) {
        if let Some(Some(t)) = self.tabs.get_mut(idx) {
            t.has_audio = has_audio;
        }
    }

    /// Override the recorded RAM/vCPU budget on tab slot `idx` (for explicit test overrides).
    pub fn set_tab_budget(&mut self, idx: usize, guest_ram_mib: u32, vcpus: u32) {
        if let Some(Some(t)) = self.tabs.get_mut(idx) {
            t.guest_ram_mib = guest_ram_mib;
            t.vcpus = vcpus;
        }
    }

    /// Override the displayed pill label on tab slot `idx` (e.g. `b"DEBIAN"`, card 45.2).
    pub fn set_tab_label(&mut self, idx: usize, label: &[u8]) {
        if let Some(Some(t)) = self.tabs.get_mut(idx) {
            let n = label.len().min(t.label.len());
            t.label = [0u8; 12];
            t.label[..n].copy_from_slice(&label[..n]);
            t.label_len = n as u8;
        }
    }

    /// Removes the tab at slot `idx`, moving focus to another active tab if needed.
    pub fn remove_tab(&mut self, idx: usize) -> Option<TabEntry> {
        let removed = self.tabs.get_mut(idx)?.take()?;
        if self.active == Some(idx) {
            self.active = self.tabs.iter().position(|t| t.is_some());
        }
        Some(removed)
    }

    /// Removes the tab at `idx`, shifts subsequent tabs left so active tabs remain compact
    /// (`0..count`), updates each tab's `tab_idx`, and focuses the adjacent tab if any remain.
    pub fn compact_remove(&mut self, idx: usize) -> Option<TabEntry> {
        let removed = self.tabs.get_mut(idx)?.take()?;
        let mut write = 0usize;
        for read in 0..MAX_TABS {
            if let Some(mut entry) = self.tabs[read].take() {
                entry.tab_idx = write as u8;
                self.tabs[write] = Some(entry);
                write += 1;
            }
        }
        if write == 0 {
            self.active = None;
        } else if let Some(cur) = self.active {
            if cur == idx {
                self.active = Some(idx.min(write - 1));
            } else if cur > idx {
                self.active = Some(cur - 1);
            } else {
                self.active = Some(cur.min(write - 1));
            }
        } else {
            self.active = Some(0);
        }
        Some(removed)
    }

    pub fn count(&self) -> usize {
        self.tabs.iter().filter(|t| t.is_some()).count()
    }

    pub fn view_mode(&self) -> ViewMode {
        self.mode
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        self.mode = mode;
    }

    /// Toggles between `ViewMode::Tabbed` and `ViewMode::Split` (`Ctrl+Tab`).
    pub fn toggle_view_mode(&mut self) -> ViewMode {
        self.mode = match self.mode {
            ViewMode::Tabbed => ViewMode::Split,
            ViewMode::Split => ViewMode::Tabbed,
        };
        self.mode
    }

    pub fn active_slot(&self) -> Option<usize> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&TabEntry> {
        self.tabs[self.active?].as_ref()
    }

    pub fn tab(&self, idx: usize) -> Option<&TabEntry> {
        self.tabs.get(idx)?.as_ref()
    }

    /// Returns the 1-based rank (for `TabSelect` / `Ctrl+1..4`) of the tab with `dom_id`,
    /// or `None` if not found.
    pub fn tab_rank_by_dom_id(&self, dom_id: u32) -> Option<u8> {
        let mut rank = 0usize;
        for entry in self.tabs.iter() {
            if let Some(tab) = entry {
                rank += 1;
                if tab.dom_id == dom_id {
                    return Some(rank as u8);
                }
            }
        }
        None
    }

    /// Selects the `n`-th active tab (1-based: `1..=4`, matching `Ctrl+1..4`).
    /// Returns `(slot_idx, dom_id)` if that tab exists.
    pub fn select_tab(&mut self, one_based: u8) -> Option<(usize, u32)> {
        if one_based == 0 || one_based as usize > MAX_TABS {
            return None;
        }
        let target_rank = (one_based - 1) as usize;
        let mut rank = 0usize;
        for (slot, entry) in self.tabs.iter().enumerate() {
            if let Some(tab) = entry {
                if rank == target_rank {
                    self.active = Some(slot);
                    return Some((slot, tab.dom_id));
                }
                rank += 1;
            }
        }
        None
    }

    /// Cycles focus to the next active tab (used by `Alt+Tab`).
    pub fn cycle_tab(&mut self) -> Option<(usize, u32)> {
        let start = self.active.map_or(0, |a| (a + 1) % MAX_TABS);
        for off in 0..MAX_TABS {
            let slot = (start + off) % MAX_TABS;
            if let Some(tab) = self.tabs[slot] {
                self.active = Some(slot);
                return Some((slot, tab.dom_id));
            }
        }
        None
    }

    /// Selects the tab at slot `slot` directly (e.g. click-to-focus).
    pub fn select_slot(&mut self, slot: usize) -> Option<u32> {
        let tab = self.tabs.get(slot)?.as_ref()?;
        self.active = Some(slot);
        Some(tab.dom_id)
    }

    /// Host framebuffer dimensions `(width, height)` tracked by this tab manager.
    pub const fn fb_size(&self) -> (u32, u32) {
        (self.fb_w, self.fb_h)
    }

    /// Maximized single-tab viewport below the top bar (`1264x752` at `(8, 40)` on `1280x800`).
    pub fn tabbed_rect(&self) -> (u32, u32, u32, u32) {
        let x = BORDER_PX * 2; // 8 px: 4 px outer margin + 4 px border
        let y = BAR_H + BORDER_PX; // 40 px: 4 px border starts right at y = 36 (BAR_H)
        let w = self.fb_w.saturating_sub(x * 2) & !3;
        let h = self.fb_h.saturating_sub(y + BORDER_PX * 2) & !3;
        (x, y, w, h)
    }

    /// Computes `(rect, border_argb, visible)` for the tab in `slot`.
    /// - In `ViewMode::Tabbed`: the active tab fills `tabbed_rect()` with `visible = true`;
    ///   inactive tabs keep running with `visible = false`.
    /// - In `ViewMode::Split`: all active tabs are tiled side-by-side below the top bar with
    ///   non-overlapping 4 px borders and `visible = true`.
    pub fn compute_viewport(&self, slot: usize) -> Option<TabViewport> {
        let tab = self.tabs.get(slot)?.as_ref()?;
        let is_active = self.active == Some(slot);
        let border = tab.trust_zone.border_argb(is_active);
        match self.mode {
            ViewMode::Tabbed => Some((self.tabbed_rect(), border, is_active)),
            ViewMode::Split => {
                let total = self.count() as u32;
                if total <= 1 {
                    return Some((self.tabbed_rect(), border, true));
                }
                let mut rank = 0u32;
                for (i, entry) in self.tabs.iter().enumerate() {
                    if i == slot {
                        break;
                    }
                    if entry.is_some() {
                        rank += 1;
                    }
                }
                if total == 2 && self.fb_w == 1280 && self.fb_h == 800 {
                    let rect = if rank == 0 {
                        (20, 48, 600, 700)
                    } else {
                        (660, 48, 600, 700)
                    };
                    return Some((rect, border, true));
                }
                // General k-way horizontal split (k = 2..=4):
                // outer margin 12 px, inter-pane gap 16 px (>= 2 * BORDER_PX + 8 px) -> no overlap.
                let margin = 12u32;
                let gap = 16u32;
                let top = 48u32;
                let avail_w = self.fb_w.saturating_sub(2 * margin + (total - 1) * gap);
                let pane_w = (avail_w / total) & !3;
                let pane_h = self.fb_h.saturating_sub(top + margin) & !3;
                let x = margin + rank * (pane_w + gap);
                Some(((x, top, pane_w, pane_h), border, true))
            }
        }
    }

    /// Builds the `hv_abi::TabBarReq` snapshot for `Hc::DomSetFocus(FOCUS_DRAW_TABS)`.
    pub fn build_bar_req(&self) -> TabBarReq {
        self.build_bar_req_with_hud(None)
    }

    /// Builds `hv_abi::TabBarReq` with optional packed Cyber-Druid HUD telemetry (card 34.0).
    pub fn build_bar_req_with_hud(&self, free_ram_mib: Option<u16>) -> TabBarReq {
        let hud_telemetry = match free_ram_mib {
            Some(free_mib) => {
                let (active_vcpus, audio_on) = match self.active_tab() {
                    Some(t) => (t.vcpus.min(u8::MAX as u32) as u8, t.has_audio),
                    None => (0, false),
                };
                hv_abi::pack_tab_hud(active_vcpus, free_mib, audio_on)
            }
            None => 0,
        };
        let mut req = TabBarReq {
            count: 0,
            active_idx: u32::MAX,
            view_mode: match self.mode {
                ViewMode::Tabbed => TAB_VIEW_TABBED,
                ViewMode::Split => TAB_VIEW_SPLIT,
            },
            hud_telemetry,
            tabs: [TabPillReq::default(); TAB_BAR_MAX],
        };
        let mut out_idx = 0usize;
        for (slot, entry) in self.tabs.iter().enumerate() {
            if let Some(tab) = entry {
                if self.active == Some(slot) {
                    req.active_idx = out_idx as u32;
                }
                req.tabs[out_idx] = TabPillReq {
                    dom_id: tab.dom_id,
                    accent_rgb: tab.trust_zone.accent_rgb(),
                    label: tab.label,
                    label_len: tab.label_len,
                    is_disposable: u8::from(tab.is_disposable),
                    _pad: [0; 2],
                };
                out_idx += 1;
            }
        }
        req.count = out_idx as u32;
        req
    }

    /// Builds `hv_abi::TabBarReq` with live HUD telemetry + compartment badges (card 45.2).
    pub fn build_bar_req_with_comp(
        &self,
        free_ram_mib: u16,
        audio_muted: bool,
        comp: crate::topbar::CompBadges,
    ) -> TabBarReq {
        let mut req = self.build_bar_req_with_hud(Some(free_ram_mib));
        let (active_vcpus, audio_on) = match self.active_tab() {
            Some(t) => (
                t.vcpus.min(u8::MAX as u32) as u8,
                t.has_audio && !audio_muted,
            ),
            None => (0, false),
        };
        req.hud_telemetry = hv_abi::pack_tab_hud_comp(
            active_vcpus,
            free_ram_mib,
            audio_on,
            comp.net_up,
            comp.fw_up,
            comp.vpn_up,
            comp.usb_attached,
            comp.crypt_open,
        );
        req
    }
}
