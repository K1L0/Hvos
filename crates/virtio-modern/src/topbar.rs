//! Pure, `no_std`, zero-`alloc` Cyber-Druid top-bar compartment badge formatting & hitbox layout
//! (card 45.2). Shared between `virtio-modern::gpu2d` (kernel renderer + host unit tests) and
//! `dom0-rt` (pointer click hit-testing + diagnostics) so rendered pixels and click hitboxes match
//! 1:1 by construction.

/// Height of the Cyber-Druid top bar in pixels (must match `gpu2d::BAR_H`).
pub const TOPBAR_H: u32 = 32;
/// Width of one 8x16 glyph cell in pixels (must match `gpu2d::FONT_W`).
pub const TOPBAR_FONT_W: u32 = 8;

/// Live compartment status badges rendered on the Cyber-Druid top bar (card 45.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompBadges {
    pub net_up: bool,
    pub fw_up: bool,
    pub vpn_up: bool,
    pub usb_attached: bool,
    pub crypt_open: bool,
}

/// Interactive click targets on the `32px` top bar (card 45.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBarHit {
    /// Tab pill `0..TAB_BAR_MAX`.
    Tab(usize),
    /// `[+ TAB]` launcher pill.
    AddTab,
    /// `[+ DEB]` quick `debian-13` AppVM spawn pill.
    AddDeb,
    /// `[TAB]` / `[SPLIT]` view-mode toggle pill.
    ModeToggle,
    /// `VPN:UP` / `VPN:DN` live `sys-vpn` toggle badge.
    VpnToggle,
    /// `USB:ON` / `USB:OFF` live `sys-usb` attach/detach badge.
    UsbToggle,
    /// `SND:ON` / `SND:MUTE` global audio mixer mute toggle badge.
    SndToggle,
}

/// Horizontal pixel span `[x, x + w)` of one clickable element in rows `0..TOPBAR_H` (card 45.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopBarHitbox {
    pub x: u32,
    pub w: u32,
    pub hit: TopBarHit,
}

/// Maximum number of clickable regions returned by [`compute_topbar_hitboxes`].
pub const TOPBAR_MAX_HITBOXES: usize = 12;

/// Minimal per-tab descriptor needed for horizontal hitbox calculation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopBarTab<'a> {
    pub dom_id: u32,
    pub label: &'a [u8],
    pub is_disposable: bool,
}

/// Minimal HUD descriptor needed for right-side hitbox calculation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopBarHudSpec {
    pub active_vcpus: u8,
    pub free_ram_mib: u16,
    pub audio_on: bool,
}

/// Format the compartment status badges (`NET:UP FW:ON VPN:DN USB:OFF CRYPT:LOCK`) into `buf`
/// and return the byte length (card 45.2).
pub fn format_comp_badges(c: CompBadges, buf: &mut [u8; 64]) -> usize {
    let parts: [&[u8]; 5] = [
        if c.net_up { b"NET:UP" } else { b"NET:DN" },
        if c.fw_up { b"FW:ON" } else { b"FW:OFF" },
        if c.vpn_up { b"VPN:UP" } else { b"VPN:DN" },
        if c.usb_attached {
            b"USB:ON"
        } else {
            b"USB:OFF"
        },
        if c.crypt_open {
            b"CRYPT:OPEN"
        } else {
            b"CRYPT:LOCK"
        },
    ];
    let mut n = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if i > 0 && n < buf.len() {
            buf[n] = b' ';
            n += 1;
        }
        let take = part.len().min(buf.len() - n);
        buf[n..n + take].copy_from_slice(&part[..take]);
        n += take;
    }
    n
}

const fn decimal_len(mut n: u32) -> usize {
    if n == 0 {
        return 1;
    }
    let mut len = 0;
    while n > 0 {
        n /= 10;
        len += 1;
    }
    len
}

fn tab_pill_chars(i: usize, tab: &TopBarTab) -> usize {
    // "[" + (i+1) + ": " + (label | "d" + dom_id) + optional "*" + "]"
    let body = if tab.label.is_empty() {
        1 + decimal_len(tab.dom_id)
    } else {
        tab.label.len()
    };
    1 + decimal_len((i + 1) as u32) + 2 + body + usize::from(tab.is_disposable) + 1
}

/// Compute the exact horizontal hitboxes of every interactive element on the `32px` top bar for
/// framebuffer width `width` (card 45.2).
pub fn compute_topbar_hitboxes(
    width: u32,
    tabs: &[TopBarTab],
    split_mode: bool,
    hud: Option<TopBarHudSpec>,
    comp: Option<CompBadges>,
) -> ([Option<TopBarHitbox>; TOPBAR_MAX_HITBOXES], usize) {
    let mut out = [None; TOPBAR_MAX_HITBOXES];
    let mut n = 0usize;
    let mut push = |x: u32, w: u32, hit: TopBarHit| {
        if n < TOPBAR_MAX_HITBOXES && w > 0 {
            out[n] = Some(TopBarHitbox { x, w, hit });
            n += 1;
        }
    };

    // "HVOS" starts at x=10 (4 chars * TOPBAR_FONT_W) + 12 gap = 54.
    let mut x = 10 + 4 * TOPBAR_FONT_W + 12;
    for (i, tab) in tabs.iter().enumerate() {
        let chars = tab_pill_chars(i, tab).min(32) as u32;
        let w = 6 + 10 + 6 + chars * TOPBAR_FONT_W + 6;
        push(x, w, TopBarHit::Tab(i));
        x = x.saturating_add(w + 6);
    }

    // [+ TAB] pill.
    let aw = 12 + 7 * TOPBAR_FONT_W;
    push(x, aw, TopBarHit::AddTab);
    x = x.saturating_add(aw + 6);

    // [+ DEB] pill (card 45.2, shown whenever compartment badges are active).
    if comp.is_some() {
        let dw = 12 + 7 * TOPBAR_FONT_W;
        push(x, dw, TopBarHit::AddDeb);
        x = x.saturating_add(dw + 6);
    }

    // [SPLIT] or [TAB] pill.
    let mode_len = if split_mode { 7u32 } else { 5u32 };
    let mw = 12 + mode_len * TOPBAR_FONT_W;
    push(x, mw, TopBarHit::ModeToggle);
    let left_end = x.saturating_add(mw);

    // Right-aligned telemetry HUD (contains clickable SND:ON / SND:MUTE span).
    let mut right_edge = width.saturating_sub(10);
    if let Some(h) = hud {
        let vcpu_len = 5 + decimal_len(u32::from(h.active_vcpus));
        let ram_len = 4 + decimal_len(u32::from(h.free_ram_mib)) + 3;
        let snd_len = if h.audio_on { 6usize } else { 8usize };
        let sep_len = 3usize;
        let total_chars = vcpu_len + sep_len + ram_len + sep_len + snd_len;
        let hw = 16 + total_chars as u32 * TOPBAR_FONT_W;
        let hx = right_edge.saturating_sub(hw);
        if hx > left_end.saturating_add(6) {
            let snd_x = hx + 8 + (vcpu_len + sep_len + ram_len + sep_len) as u32 * TOPBAR_FONT_W;
            let snd_w = snd_len as u32 * TOPBAR_FONT_W + 4;
            push(snd_x, snd_w, TopBarHit::SndToggle);
            right_edge = hx.saturating_sub(8);
        }
    }

    // Right-aligned live compartment status pill (card 45.2: NET/FW/VPN/USB/CRYPT).
    if let Some(c) = comp {
        let s_net_len = 6u32;
        let s_fw_len = if c.fw_up { 5u32 } else { 6u32 };
        let s_vpn_len = 6u32;
        let s_usb_len = if c.usb_attached { 6u32 } else { 7u32 };
        let s_crypt_len = 10u32;
        let total_chars =
            s_net_len + 1 + s_fw_len + 1 + s_vpn_len + 1 + s_usb_len + 1 + s_crypt_len;
        let cw = 12 + total_chars * TOPBAR_FONT_W;
        let cx = right_edge.saturating_sub(cw);
        if cx > left_end.saturating_add(6) {
            let vpn_x = cx + 6 + (s_net_len + 1 + s_fw_len + 1) * TOPBAR_FONT_W;
            let vpn_w = s_vpn_len * TOPBAR_FONT_W;
            push(vpn_x, vpn_w, TopBarHit::VpnToggle);
            let usb_x = vpn_x + (s_vpn_len + 1) * TOPBAR_FONT_W;
            let usb_w = s_usb_len * TOPBAR_FONT_W;
            push(usb_x, usb_w, TopBarHit::UsbToggle);
        }
    }

    (out, n)
}

/// Hit-test a host pointer click `(x, y)` against the `32px` top bar (card 45.2).
pub fn hit_test_topbar(
    width: u32,
    tabs: &[TopBarTab],
    split_mode: bool,
    hud: Option<TopBarHudSpec>,
    comp: Option<CompBadges>,
    x: u32,
    y: u32,
) -> Option<TopBarHit> {
    if y >= TOPBAR_H {
        return None;
    }
    let (boxes, n) = compute_topbar_hitboxes(width, tabs, split_mode, hud, comp);
    for hb in boxes[..n].iter().flatten() {
        if x >= hb.x && x < hb.x.saturating_add(hb.w) {
            return Some(hb.hit);
        }
    }
    None
}
