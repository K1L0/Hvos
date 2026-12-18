//! Pure bare-metal boot-cmdline flag parsing and host NVMe write-protection policy (Batch 51).
//!
//! Shared between the `#![no_std]` hypervisor kernel (`crates/kernel`) and host unit tests so
//! every bare-metal safety invariant is deterministically verified without hardware.

/// Parsed Limine kernel command-line flags governing bare-metal safety behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BootFlags {
    /// `hvos_no_nvme=1` (or `hvos_no_nvme`): bypass host PCIe NVMe probing and binding completely.
    pub no_nvme: bool,
    /// `hvos_safe_ro=1` (or `hvos_safe_ro`): hard-lock NVMe read-only (blocks writes and
    /// `nvme-format-hvos` / `set_safe_ro(false)` unlocks).
    pub force_safe_ro: bool,
    /// `hvos_nvme_rw=1`: explicit bare-metal opt-in allowing RW when `HVOSNVME` magic is present.
    pub allow_nvme_rw: bool,
    /// `hvos_panic_test=1`: trigger an intentional early boot panic to verify GOP panic output.
    pub panic_test: bool,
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
                _ => {}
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
}
