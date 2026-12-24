//! Pure bare-metal boot-cmdline flag parsing and host NVMe write-protection policy (Batch 51).
//!
//! Shared between the `#![no_std]` hypervisor kernel (`crates/kernel`) and host unit tests so
//! every bare-metal safety invariant is deterministically verified without hardware.

/// Preferred host persistence block backend selected via `hvos_blk=...`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BlkBackendPref {
    /// Automatic selection: NVMe when enabled & present, else AHCI when present (including
    /// auto-preferring AHCI when `hvos_no_nvme=1`), else legacy `virtio-blk`.
    #[default]
    Auto,
    /// Explicitly prefer bare-metal NVMe (still skipped if `hvos_no_nvme=1`).
    Nvme,
    /// Explicitly prefer bare-metal AHCI (SATA); leaves NVMe untouched.
    Ahci,
    /// Explicitly prefer legacy host `virtio-blk`.
    Virtio,
}

/// Integer display scale policy selected via `hvos_fb_scale=auto|1|2|3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FbScalePref {
    /// Automatically pick the largest exact integer scale factor (`1..=3`, or `4` on 8K)
    /// that fits `eff_w x eff_h` inside the raw GOP framebuffer, centered if there is a remainder.
    #[default]
    Auto,
    /// Fixed integer scale factor (`1`, `2`, or `3`), clamped to fit inside the raw GOP surface.
    Fixed(u32),
}

/// Computed integer scale factor and centered origin `(dst_x, dst_y)` in raw GOP pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FbScaleLayout {
    pub scale: u32,
    pub dst_x: u32,
    pub dst_y: u32,
}

/// Parsed Limine kernel command-line flags governing bare-metal safety behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BootFlags {
    /// `hvos_no_nvme=1` (or `hvos_no_nvme`): bypass host PCIe NVMe probing and binding completely.
    pub no_nvme: bool,
    /// `hvos_safe_ro=1` (or `hvos_safe_ro`): hard-lock NVMe read-only (blocks writes and
    /// `nvme-format-hvos` / `set_safe_ro(false)` unlocks) and hard-lock unformatted AHCI drives.
    /// A formatted AHCI drive carrying a verified `HVOSAHCI` signature header is permitted to
    /// back persistent disk slots even in bare-metal safe mode.
    pub force_safe_ro: bool,
    /// `hvos_nvme_rw=1`: explicit bare-metal opt-in allowing RW when `HVOSNVME` magic is present.
    pub allow_nvme_rw: bool,
    /// `hvos_panic_test=1`: trigger an intentional early boot panic to verify GOP panic output.
    pub panic_test: bool,
    /// `hvos_blk=auto|nvme|ahci|virtio`: explicit host persistence block backend selector.
    pub blk_pref: BlkBackendPref,
    /// `hvos_fb_max=<W>x<H>` or `hvos_fb_cap=<W>x<H>`: cap effective GOP framebuffer dimensions
    /// while preserving hardware pitch (e.g. `1280x720` on 4K TVs if UEFI ignores `resolution:`).
    pub fb_max: Option<(u32, u32)>,
    /// `hvos_fb_max=native` / `hvos_fb_max=0` / `hvos_fb_cap=native`: disable automatic bare-metal
    /// high-DPI framebuffer capping and use the full native GOP resolution.
    pub fb_native: bool,
    /// `hvos_fb_scale=auto|1|2|3`: integer scaling applied when flushing the `eff_w x eff_h`
    /// shadow buffer to a larger physical GOP surface (default `Auto`).
    pub fb_scale: FbScalePref,
    /// `hvos_hda_bdf=<bb:dd.f>`: explicit host HDA controller PCI BDF override (hex,
    /// case-insensitive, e.g. `01:00.1`, `0c:00.1`, `0c:00.6`). Overrides `hvos_hda_idx=`.
    pub hda_bdf: Option<(u8, u8, u8)>,
    /// `hvos_hda_idx=<n>`: 0-based index in PCI scan order of class `0x040300` controllers.
    pub hda_idx: Option<usize>,
}

/// Resolved host HDA controller selection from boot flags and discovered PCI BDFs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdaSelectPlan {
    /// Use the default priority ranking (analog onboard first, GPU HDMI fallback).
    Default,
    /// Try the explicitly requested controller index first (fall back to default on failure).
    Preferred(usize),
    /// Explicit `hvos_hda_bdf=` did not match any discovered `0x040300` controller.
    BdfNotFound((u8, u8, u8)),
    /// Explicit `hvos_hda_idx=` was out of range for the discovered `0x040300` controllers.
    IdxOutOfRange(usize),
}

/// Parse a PCI BDF string `<bb:dd.f>` (hex, case-insensitive; `bus <= 0xFF`, `dev <= 0x1F`,
/// `func <= 7`).
pub fn parse_hda_bdf(val: &str) -> Option<(u8, u8, u8)> {
    let colon = val.find(':')?;
    let dot = val[colon + 1..].find('.')? + colon + 1;
    let bus_s = &val[..colon];
    let dev_s = &val[colon + 1..dot];
    let func_s = &val[dot + 1..];
    if bus_s.is_empty()
        || bus_s.len() > 2
        || dev_s.is_empty()
        || dev_s.len() > 2
        || func_s.len() != 1
    {
        return None;
    }
    let bus = u8::from_str_radix(bus_s, 16).ok()?;
    let dev = u8::from_str_radix(dev_s, 16).ok()?;
    let func = u8::from_str_radix(func_s, 16).ok()?;
    if dev <= 0x1F && func <= 7 {
        Some((bus, dev, func))
    } else {
        None
    }
}

/// Resolve host HDA controller selection order from `flags` and discovered `(bus, dev, func)`
/// tuples in PCI scan order. Precedence: `hvos_hda_bdf=` overrides `hvos_hda_idx=`.
pub fn resolve_hda_select(flags: BootFlags, bdfs: &[(u8, u8, u8)]) -> HdaSelectPlan {
    if let Some(target) = flags.hda_bdf {
        if let Some(idx) = bdfs.iter().position(|&b| b == target) {
            return HdaSelectPlan::Preferred(idx);
        }
        return HdaSelectPlan::BdfNotFound(target);
    }
    if let Some(idx) = flags.hda_idx {
        if idx < bdfs.len() {
            return HdaSelectPlan::Preferred(idx);
        }
        return HdaSelectPlan::IdxOutOfRange(idx);
    }
    HdaSelectPlan::Default
}

/// Default effective framebuffer cap applied on bare metal (`hypervisor=false`) when UEFI hands
/// over a high-DPI (>1920x1200, e.g. 4K TV) GOP surface and neither `hvos_fb_max=` nor
/// `hvos_fb_max=native` was specified.
pub const BARE_METAL_FB_CAP_W: u32 = 1280;
pub const BARE_METAL_FB_CAP_H: u32 = 720;

fn parse_fb_dims(val: &str) -> Option<(u32, u32)> {
    let bytes = val.as_bytes();
    let sep = bytes.iter().position(|&b| b == b'x' || b == b'X')?;
    let w_str = core::str::from_utf8(&bytes[..sep]).ok()?;
    let h_str = core::str::from_utf8(&bytes[sep + 1..]).ok()?;
    let w = w_str.parse::<u32>().ok()?;
    let h = h_str.parse::<u32>().ok()?;
    if (320..=8192).contains(&w) && (200..=4320).contains(&h) {
        Some((w, h))
    } else {
        None
    }
}

/// Compute the effective host framebuffer dimensions `(eff_w, eff_h)` from the sanitized raw GOP
/// `(raw_w, raw_h)` and parsed boot flags.
///
/// - Explicit `hvos_fb_max=WxH` / `hvos_fb_cap=WxH` clamps both dimensions to `<= (W, H)`.
/// - Explicit `hvos_fb_max=native` / `=0` keeps `(raw_w, raw_h)` uncapped.
/// - Otherwise on bare metal (`!hypervisor`), any high-DPI mode above `1920x1200` (such as a 4K
///   `3840x2160` TV when UEFI ignores `limine.conf`'s `resolution:`) automatically falls back to
///   `1280x720` so software blits and desktop compositing stay responsive.
/// - Under QEMU/KVM (`hypervisor == true`), uncapped unless explicitly requested.
pub const fn effective_fb_dims(
    raw_w: u32,
    raw_h: u32,
    flags: BootFlags,
    hypervisor: bool,
) -> (u32, u32) {
    if let Some((mw, mh)) = flags.fb_max {
        let ew = if raw_w < mw { raw_w } else { mw };
        let eh = if raw_h < mh { raw_h } else { mh };
        return (ew, eh);
    }
    if !hypervisor && !flags.fb_native && (raw_w > 1920 || raw_h > 1200) {
        let ew = if raw_w < BARE_METAL_FB_CAP_W {
            raw_w
        } else {
            BARE_METAL_FB_CAP_W
        };
        let eh = if raw_h < BARE_METAL_FB_CAP_H {
            raw_h
        } else {
            BARE_METAL_FB_CAP_H
        };
        return (ew, eh);
    }
    (raw_w, raw_h)
}

/// Compute the exact integer display scale factor (`1..=4`) and centered raw-GOP destination
/// origin `(dst_x, dst_y)` for rendering a logical `eff_w x eff_h` surface onto `raw_w x raw_h`.
///
/// `dst_x` is rounded down to an even pixel (`& !1`) so `dst_x * 4` stays 8-byte aligned for
/// sequential `u64` WC VRAM stores.
pub const fn compute_fb_scale(
    raw_w: u32,
    raw_h: u32,
    eff_w: u32,
    eff_h: u32,
    pref: FbScalePref,
) -> FbScaleLayout {
    if eff_w == 0 || eff_h == 0 || raw_w < eff_w || raw_h < eff_h {
        return FbScaleLayout {
            scale: 1,
            dst_x: 0,
            dst_y: 0,
        };
    }
    let fit_x = raw_w / eff_w;
    let fit_y = raw_h / eff_h;
    let max_fit = if fit_x < fit_y { fit_x } else { fit_y };
    let max_fit = if max_fit < 1 {
        1
    } else if max_fit > 4 {
        4
    } else {
        max_fit
    };
    let scale = match pref {
        FbScalePref::Auto => max_fit,
        FbScalePref::Fixed(req) => {
            if req < 1 {
                1
            } else if req > max_fit {
                max_fit
            } else {
                req
            }
        }
    };
    let scaled_w = eff_w * scale;
    let scaled_h = eff_h * scale;
    let dst_x = ((raw_w - scaled_w) / 2) & !1;
    let dst_y = (raw_h - scaled_h) / 2;
    FbScaleLayout {
        scale,
        dst_x,
        dst_y,
    }
}

impl BootFlags {
    /// Parse whitespace-separated key/value tokens from a Limine kernel command line.
    pub fn parse(cmdline: &str) -> Self {
        let mut f = Self::default();
        for tok in cmdline.split_ascii_whitespace() {
            match tok {
                "hvos_no_nvme=1" | "hvos_no_nvme" => f.no_nvme = true,
                "hvos_no_nvme=0" => f.no_nvme = false,
                "hvos_safe_ro=1" | "hvos_safe_ro" => f.force_safe_ro = true,
                "hvos_safe_ro=0" => f.force_safe_ro = false,
                "hvos_nvme_rw=1" => f.allow_nvme_rw = true,
                "hvos_nvme_rw=0" => f.allow_nvme_rw = false,
                "hvos_panic_test=1" => f.panic_test = true,
                "hvos_panic_test=0" => f.panic_test = false,
                "hvos_blk=auto" => f.blk_pref = BlkBackendPref::Auto,
                "hvos_blk=nvme" => f.blk_pref = BlkBackendPref::Nvme,
                "hvos_blk=ahci" => f.blk_pref = BlkBackendPref::Ahci,
                "hvos_blk=virtio" => f.blk_pref = BlkBackendPref::Virtio,
                "hvos_fb_scale=auto" => f.fb_scale = FbScalePref::Auto,
                "hvos_fb_scale=1" => f.fb_scale = FbScalePref::Fixed(1),
                "hvos_fb_scale=2" => f.fb_scale = FbScalePref::Fixed(2),
                "hvos_fb_scale=3" => f.fb_scale = FbScalePref::Fixed(3),
                _ => {
                    if let Some(val) = tok.strip_prefix("hvos_hda_bdf=") {
                        if let Some(bdf) = parse_hda_bdf(val) {
                            f.hda_bdf = Some(bdf);
                        }
                    } else if let Some(val) = tok.strip_prefix("hvos_hda_idx=") {
                        if let Ok(idx) = val.parse::<usize>() {
                            f.hda_idx = Some(idx);
                        }
                    } else {
                        let fb_val = tok
                            .strip_prefix("hvos_fb_max=")
                            .or_else(|| tok.strip_prefix("hvos_fb_cap="));
                        if let Some(val) = fb_val {
                            match val {
                                "0" | "off" | "none" | "native" => {
                                    f.fb_max = None;
                                    f.fb_native = true;
                                }
                                _ => {
                                    if let Some(dims) = parse_fb_dims(val) {
                                        f.fb_max = Some(dims);
                                        f.fb_native = false;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        f
    }
}

/// Inputs to the host NVMe probe & write-protection policy decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NvmePolicyInput {
    /// `CPUID 0x1 ECX[31]` — `false` on bare-metal hardware, `true` under QEMU/KVM/hypervisors.
    pub hypervisor: bool,
    /// True when LBA 0 begins with [`crate::HVOS_NVME_MAGIC`] (`HVOSNVME`).
    pub has_hvos_magic: bool,
    /// True when the controller reports `QEMU NVMe` + `hvos*` serial + zeroed LBA 0.
    pub is_qemu_ci: bool,
    /// Parsed Limine kernel command-line flags.
    pub flags: BootFlags,
}

/// Result of evaluating the host NVMe safety policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NvmeProbeAction {
    /// Do not probe or bind any host NVMe controller (never touch BAR0 or reset controller).
    Skip,
    /// Bind the NVMe controller with the specified initial `safe_ro` guard and human-readable reason.
    Bind {
        safe_ro: bool,
        /// When true, runtime `nvme-format-hvos` / `set_safe_ro(false)` unlocks are also refused.
        hard_locked_ro: bool,
        reason: &'static str,
    },
}

/// Decide whether host NVMe should be skipped or bound read-only / read-write.
///
/// Bare-metal safety guarantee: whenever `hypervisor == false`, `safe_ro` ALWAYS defaults to
/// `true` (even if LBA 0 contains `HVOSNVME` magic) unless `hvos_nvme_rw=1` is explicitly passed
/// alongside `HVOSNVME` magic and `hvos_safe_ro=1` is NOT set. Under QEMU/KVM (`hypervisor=true`),
/// existing CI/gate behavior is preserved unless `hvos_no_nvme=1` or `hvos_safe_ro=1` is set.
pub const fn decide_nvme_policy(input: NvmePolicyInput) -> NvmeProbeAction {
    if input.flags.no_nvme {
        return NvmeProbeAction::Skip;
    }
    if input.flags.force_safe_ro {
        return NvmeProbeAction::Bind {
            safe_ro: true,
            hard_locked_ro: true,
            reason: "cmdline hvos_safe_ro=1",
        };
    }
    if !input.hypervisor {
        if input.flags.allow_nvme_rw && input.has_hvos_magic {
            return NvmeProbeAction::Bind {
                safe_ro: false,
                hard_locked_ro: false,
                reason: "bare-metal opt-in hvos_nvme_rw=1 + HVOSNVME magic",
            };
        }
        return NvmeProbeAction::Bind {
            safe_ro: true,
            hard_locked_ro: false,
            reason: "bare-metal default (hypervisor=false)",
        };
    }
    // Under a hypervisor (QEMU/KVM): preserve existing gate-35.0 and QEMU CI NVMe workflows.
    if input.has_hvos_magic {
        NvmeProbeAction::Bind {
            safe_ro: false,
            hard_locked_ro: false,
            reason: "HVOSNVME magic on LBA 0",
        }
    } else if input.is_qemu_ci {
        NvmeProbeAction::Bind {
            safe_ro: false,
            hard_locked_ro: false,
            reason: "QEMU CI blank NVMe",
        }
    } else {
        NvmeProbeAction::Bind {
            safe_ro: true,
            hard_locked_ro: false,
            reason: "no HVOSNVME magic on LBA 0",
        }
    }
}

/// Inputs to the host AHCI (SATA) safe-probe & write-protection policy decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AhciPolicyInput {
    /// `CPUID 0x1 ECX[31]` — `false` on bare-metal hardware, `true` under QEMU/KVM.
    pub hypervisor: bool,
    /// True when LBA 0 carries a verified `HVOSAHCI` (or `HVOSNVME`) persistent disk header.
    pub has_hvos_magic: bool,
    /// Parsed Limine kernel command-line flags.
    pub flags: BootFlags,
}

/// Result of evaluating the host AHCI (SATA) safety policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AhciProbeAction {
    /// Bind the AHCI SATA disk with the specified initial `safe_ro` guard and human-readable reason.
    Bind {
        safe_ro: bool,
        /// When true, runtime `ahci-format-hvos` / `set_safe_ro(false)` unlocks are refused.
        hard_locked_ro: bool,
        /// True when bare-metal safe mode allows persistent disk slots on this formatted AHCI disk.
        allow_persist_slots: bool,
        reason: &'static str,
    },
}

/// Decide the write-protection guard for a discovered AHCI SATA disk.
///
/// Safety guarantees:
/// - Any unformatted SATA disk (`has_hvos_magic == false`) ALWAYS mounts read-only (`safe_ro=true`)
///   on both bare metal and QEMU until explicitly formatted with `ahci-format-hvos --confirm`.
/// - When `hvos_safe_ro=1` is set on an unformatted SATA disk, `hard_locked_ro=true` refuses even
///   runtime format/unlock so live-USB read-only validation cannot accidentally mutate a drive.
/// - Once a SATA disk carries a checksum-verified `HVOSAHCI` persistent disk header, writes and
///   persistent disk slots are enabled (`safe_ro=false`, `allow_persist_slots=true`) even in
///   bare-metal safe mode (while `hvos_no_nvme=1` keeps NVMe untouched).
pub const fn decide_ahci_policy(input: AhciPolicyInput) -> AhciProbeAction {
    if input.has_hvos_magic {
        if !input.hypervisor || input.flags.force_safe_ro {
            return AhciProbeAction::Bind {
                safe_ro: false,
                hard_locked_ro: false,
                allow_persist_slots: true,
                reason: "formatted HVOSAHCI disk in bare-metal safe mode",
            };
        }
        return AhciProbeAction::Bind {
            safe_ro: false,
            hard_locked_ro: false,
            allow_persist_slots: true,
            reason: "verified HVOSAHCI header on LBA 0",
        };
    }
    if input.flags.force_safe_ro {
        return AhciProbeAction::Bind {
            safe_ro: true,
            hard_locked_ro: true,
            allow_persist_slots: false,
            reason: "unformatted AHCI + cmdline hvos_safe_ro=1",
        };
    }
    AhciProbeAction::Bind {
        safe_ro: true,
        hard_locked_ro: false,
        allow_persist_slots: false,
        reason: "no verified HVOSAHCI header on LBA 0",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cmdline_flags_and_overrides() {
        assert_eq!(BootFlags::parse(""), BootFlags::default());
        assert_eq!(BootFlags::parse("   foo=bar  baz "), BootFlags::default());

        let f = BootFlags::parse("hvos_no_nvme=1 hvos_safe_ro=1");
        assert!(f.no_nvme);
        assert!(f.force_safe_ro);
        assert!(!f.allow_nvme_rw);
        assert!(!f.panic_test);

        let f2 = BootFlags::parse("hvos_no_nvme hvos_safe_ro hvos_nvme_rw=1 hvos_panic_test=1");
        assert!(f2.no_nvme);
        assert!(f2.force_safe_ro);
        assert!(f2.allow_nvme_rw);
        assert!(f2.panic_test);

        // Last token wins for explicit =0 reset.
        let f3 = BootFlags::parse("hvos_no_nvme=1 hvos_no_nvme=0 hvos_safe_ro=1 hvos_safe_ro=0");
        assert!(!f3.no_nvme);
        assert!(!f3.force_safe_ro);
    }

    #[test]
    fn bare_metal_defaults_safe_ro_even_with_magic() {
        // Bare metal (hypervisor=false) with no flags: MUST stay safe_ro=true even if LBA 0 has magic.
        let act = decide_nvme_policy(NvmePolicyInput {
            hypervisor: false,
            has_hvos_magic: true,
            is_qemu_ci: true,
            flags: BootFlags::default(),
        });
        assert!(matches!(
            act,
            NvmeProbeAction::Bind {
                safe_ro: true,
                hard_locked_ro: false,
                ..
            }
        ));

        // Bare metal with opt-in hvos_nvme_rw=1 STILL requires HVOSNVME magic.
        let act_no_magic = decide_nvme_policy(NvmePolicyInput {
            hypervisor: false,
            has_hvos_magic: false,
            is_qemu_ci: false,
            flags: BootFlags::parse("hvos_nvme_rw=1"),
        });
        assert!(matches!(
            act_no_magic,
            NvmeProbeAction::Bind { safe_ro: true, .. }
        ));

        // Bare metal with BOTH hvos_nvme_rw=1 AND HVOSNVME magic allows RW.
        let act_opt_in = decide_nvme_policy(NvmePolicyInput {
            hypervisor: false,
            has_hvos_magic: true,
            is_qemu_ci: false,
            flags: BootFlags::parse("hvos_nvme_rw=1"),
        });
        assert!(matches!(
            act_opt_in,
            NvmeProbeAction::Bind { safe_ro: false, .. }
        ));
    }

    #[test]
    fn skip_and_force_safe_ro_override_everything() {
        let skip = decide_nvme_policy(NvmePolicyInput {
            hypervisor: true,
            has_hvos_magic: true,
            is_qemu_ci: true,
            flags: BootFlags::parse("hvos_no_nvme=1 hvos_nvme_rw=1"),
        });
        assert_eq!(skip, NvmeProbeAction::Skip);

        let hard_ro = decide_nvme_policy(NvmePolicyInput {
            hypervisor: true,
            has_hvos_magic: true,
            is_qemu_ci: true,
            flags: BootFlags::parse("hvos_safe_ro=1 hvos_nvme_rw=1"),
        });
        assert!(matches!(
            hard_ro,
            NvmeProbeAction::Bind {
                safe_ro: true,
                hard_locked_ro: true,
                ..
            }
        ));
    }

    #[test]
    fn hypervisor_preserves_existing_gate_behavior() {
        // gate-35.0: unformatted non-CI NVMe under KVM starts safe_ro=true.
        let g35 = decide_nvme_policy(NvmePolicyInput {
            hypervisor: true,
            has_hvos_magic: false,
            is_qemu_ci: false,
            flags: BootFlags::default(),
        });
        assert!(matches!(
            g35,
            NvmeProbeAction::Bind {
                safe_ro: true,
                hard_locked_ro: false,
                ..
            }
        ));

        // QEMU CI blank NVMe under KVM starts safe_ro=false.
        let ci = decide_nvme_policy(NvmePolicyInput {
            hypervisor: true,
            has_hvos_magic: false,
            is_qemu_ci: true,
            flags: BootFlags::default(),
        });
        assert!(matches!(ci, NvmeProbeAction::Bind { safe_ro: false, .. }));

        // Formatted HVOSNVME drive under KVM starts safe_ro=false.
        let fmt = decide_nvme_policy(NvmePolicyInput {
            hypervisor: true,
            has_hvos_magic: true,
            is_qemu_ci: false,
            flags: BootFlags::default(),
        });
        assert!(matches!(fmt, NvmeProbeAction::Bind { safe_ro: false, .. }));
    }

    #[test]
    fn ahci_policy_safe_probe_and_bare_metal_persist() {
        let f_blk = BootFlags::parse("hvos_no_nvme=1 hvos_blk=ahci");
        assert!(f_blk.no_nvme);
        assert_eq!(f_blk.blk_pref, BlkBackendPref::Ahci);

        // Unformatted SATA disk under QEMU or bare metal MUST default read-only.
        let unfmt_qemu = decide_ahci_policy(AhciPolicyInput {
            hypervisor: true,
            has_hvos_magic: false,
            flags: BootFlags::parse("hvos_no_nvme=1"),
        });
        assert!(matches!(
            unfmt_qemu,
            AhciProbeAction::Bind {
                safe_ro: true,
                hard_locked_ro: false,
                allow_persist_slots: false,
                ..
            }
        ));

        // Unformatted SATA disk with hvos_safe_ro=1 is hard-locked RO (refuses format).
        let unfmt_safe = decide_ahci_policy(AhciPolicyInput {
            hypervisor: false,
            has_hvos_magic: false,
            flags: BootFlags::parse("hvos_no_nvme=1 hvos_safe_ro=1"),
        });
        assert!(matches!(
            unfmt_safe,
            AhciProbeAction::Bind {
                safe_ro: true,
                hard_locked_ro: true,
                allow_persist_slots: false,
                ..
            }
        ));

        // Formatted HVOSAHCI disk on bare metal with safe-mode flags enables persistent slots.
        let fmt_bare = decide_ahci_policy(AhciPolicyInput {
            hypervisor: false,
            has_hvos_magic: true,
            flags: BootFlags::parse("hvos_no_nvme=1 hvos_safe_ro=1"),
        });
        assert!(matches!(
            fmt_bare,
            AhciProbeAction::Bind {
                safe_ro: false,
                hard_locked_ro: false,
                allow_persist_slots: true,
                ..
            }
        ));

        // NVMe remains completely skipped whenever hvos_no_nvme=1 is set alongside AHCI.
        assert_eq!(
            decide_nvme_policy(NvmePolicyInput {
                hypervisor: false,
                has_hvos_magic: true,
                is_qemu_ci: false,
                flags: BootFlags::parse("hvos_no_nvme=1 hvos_blk=ahci"),
            }),
            NvmeProbeAction::Skip
        );
    }

    #[test]
    fn fb_max_cap_cmdline_and_bare_metal_4k_fallback() {
        // Explicit hvos_fb_max=1280x720 and alias hvos_fb_cap=1280X720 clamp 4K -> 1280x720.
        let f1 = BootFlags::parse("hvos_no_nvme=1 hvos_fb_max=1280x720");
        assert_eq!(f1.fb_max, Some((1280, 720)));
        assert!(!f1.fb_native);
        assert_eq!(effective_fb_dims(3840, 2160, f1, true), (1280, 720));
        assert_eq!(effective_fb_dims(1024, 768, f1, true), (1024, 720));

        let f2 = BootFlags::parse("hvos_fb_cap=1600X900");
        assert_eq!(f2.fb_max, Some((1600, 900)));
        assert_eq!(effective_fb_dims(3840, 2160, f2, false), (1600, 900));

        // Bare metal 4K without explicit flag automatically falls back to 1280x720.
        assert_eq!(
            effective_fb_dims(3840, 2160, BootFlags::default(), false),
            (1280, 720)
        );
        // Bare metal 1920x1080 or 1280x720 stays untouched.
        assert_eq!(
            effective_fb_dims(1920, 1080, BootFlags::default(), false),
            (1920, 1080)
        );
        assert_eq!(
            effective_fb_dims(1280, 720, BootFlags::default(), false),
            (1280, 720)
        );
        // QEMU/KVM preserves native resolution unless explicitly capped.
        assert_eq!(
            effective_fb_dims(3840, 2160, BootFlags::default(), true),
            (3840, 2160)
        );
        // Explicit native opt-out disables bare-metal fallback.
        let f_nat = BootFlags::parse("hvos_fb_max=1280x720 hvos_fb_max=native");
        assert_eq!(f_nat.fb_max, None);
        assert!(f_nat.fb_native);
        assert_eq!(effective_fb_dims(3840, 2160, f_nat, false), (3840, 2160));
        // Invalid dimensions are ignored cleanly.
        let f_bad = BootFlags::parse("hvos_fb_max=0x0 hvos_fb_cap=bogus");
        assert_eq!(f_bad.fb_max, None);
    }

    #[test]
    fn fb_integer_scale_cmdline_and_centering() {
        assert_eq!(BootFlags::parse("").fb_scale, FbScalePref::Auto);
        assert_eq!(
            BootFlags::parse("hvos_fb_scale=1").fb_scale,
            FbScalePref::Fixed(1)
        );
        assert_eq!(
            BootFlags::parse("hvos_fb_scale=2").fb_scale,
            FbScalePref::Fixed(2)
        );
        assert_eq!(
            BootFlags::parse("hvos_fb_scale=3").fb_scale,
            FbScalePref::Fixed(3)
        );
        assert_eq!(
            BootFlags::parse("hvos_fb_scale=2 hvos_fb_scale=auto").fb_scale,
            FbScalePref::Auto
        );
        assert_eq!(
            BootFlags::parse("hvos_fb_scale=99 hvos_fb_scale=bogus").fb_scale,
            FbScalePref::Auto
        );

        // 4K TV (3840x2160) with 1280x720 -> exact 3x full-screen fill, dst=(0,0).
        assert_eq!(
            compute_fb_scale(3840, 2160, 1280, 720, FbScalePref::Auto),
            FbScaleLayout {
                scale: 3,
                dst_x: 0,
                dst_y: 0
            }
        );
        // 1440p (2560x1440) with 1280x720 -> exact 2x full-screen fill, dst=(0,0).
        assert_eq!(
            compute_fb_scale(2560, 1440, 1280, 720, FbScalePref::Auto),
            FbScaleLayout {
                scale: 2,
                dst_x: 0,
                dst_y: 0
            }
        );
        // Ultrawide 3440x1440 with 1280x720 -> 2x centered horizontally at (440, 0).
        assert_eq!(
            compute_fb_scale(3440, 1440, 1280, 720, FbScalePref::Auto),
            FbScaleLayout {
                scale: 2,
                dst_x: 440,
                dst_y: 0
            }
        );
        // Cinema 4K 4096x2160 with 1280x720 -> 3x centered at (128, 0).
        assert_eq!(
            compute_fb_scale(4096, 2160, 1280, 720, FbScalePref::Auto),
            FbScaleLayout {
                scale: 3,
                dst_x: 128,
                dst_y: 0
            }
        );
        // Explicit 3x on 2560x1440 clamps safely to max_fit=2x.
        assert_eq!(
            compute_fb_scale(2560, 1440, 1280, 720, FbScalePref::Fixed(3)),
            FbScaleLayout {
                scale: 2,
                dst_x: 0,
                dst_y: 0
            }
        );
        // Explicit 1x on 3840x2160 centers the 1280x720 box cleanly.
        assert_eq!(
            compute_fb_scale(3840, 2160, 1280, 720, FbScalePref::Fixed(1)),
            FbScaleLayout {
                scale: 1,
                dst_x: 1280,
                dst_y: 720
            }
        );
        // Native 1280x800 stays 1x at (0,0).
        assert_eq!(
            compute_fb_scale(1280, 800, 1280, 800, FbScalePref::Auto),
            FbScaleLayout {
                scale: 1,
                dst_x: 0,
                dst_y: 0
            }
        );
    }

    #[test]
    fn hda_boot_flags_parse_and_precedence() {
        // Valid lowercase & uppercase hex BDFs.
        assert_eq!(parse_hda_bdf("01:00.1"), Some((0x01, 0x00, 1)));
        assert_eq!(parse_hda_bdf("0c:00.1"), Some((0x0C, 0x00, 1)));
        assert_eq!(parse_hda_bdf("0C:00.6"), Some((0x0C, 0x00, 6)));
        assert_eq!(parse_hda_bdf("ff:1F.7"), Some((0xFF, 0x1F, 7)));

        // Invalid BDFs rejected cleanly.
        assert_eq!(parse_hda_bdf("01:20.0"), None); // dev > 0x1F
        assert_eq!(parse_hda_bdf("01:00.8"), None); // func > 7
        assert_eq!(parse_hda_bdf("0100.1"), None);
        assert_eq!(parse_hda_bdf("01:00"), None);
        assert_eq!(parse_hda_bdf("zz:00.1"), None);
        assert_eq!(parse_hda_bdf(""), None);

        let bdfs = [(0x01, 0x00, 1), (0x0C, 0x00, 1), (0x0C, 0x00, 6)];

        // Neither set -> Default.
        let f_def = BootFlags::parse("hvos_no_nvme=1 hvos_safe_ro=1");
        assert_eq!(f_def.hda_bdf, None);
        assert_eq!(f_def.hda_idx, None);
        assert_eq!(resolve_hda_select(f_def, &bdfs), HdaSelectPlan::Default);

        // Index only -> Preferred(idx).
        let f_idx = BootFlags::parse("hvos_hda_idx=1");
        assert_eq!(f_idx.hda_idx, Some(1));
        assert_eq!(
            resolve_hda_select(f_idx, &bdfs),
            HdaSelectPlan::Preferred(1)
        );

        // Out-of-range index -> IdxOutOfRange.
        let f_oor = BootFlags::parse("hvos_hda_idx=5");
        assert_eq!(
            resolve_hda_select(f_oor, &bdfs),
            HdaSelectPlan::IdxOutOfRange(5)
        );

        // Precedence: hvos_hda_bdf= overrides hvos_hda_idx=.
        let f_both = BootFlags::parse("hvos_hda_idx=2 hvos_hda_bdf=01:00.1");
        assert_eq!(f_both.hda_bdf, Some((0x01, 0x00, 1)));
        assert_eq!(f_both.hda_idx, Some(2));
        assert_eq!(
            resolve_hda_select(f_both, &bdfs),
            HdaSelectPlan::Preferred(0)
        );

        // Missing BDF -> BdfNotFound (still overrides idx so fallback logs clearly).
        let f_miss = BootFlags::parse("hvos_hda_idx=1 hvos_hda_bdf=0a:00.0");
        assert_eq!(
            resolve_hda_select(f_miss, &bdfs),
            HdaSelectPlan::BdfNotFound((0x0A, 0x00, 0))
        );

        // Invalid BDF token ignored cleanly, falling back to valid idx if present.
        let f_bad = BootFlags::parse("hvos_hda_bdf=bad hvos_hda_idx=2");
        assert_eq!(f_bad.hda_bdf, None);
        assert_eq!(
            resolve_hda_select(f_bad, &bdfs),
            HdaSelectPlan::Preferred(2)
        );
    }
}
