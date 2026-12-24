//! Pure AMD Zen 4 side-channel mitigation decoding, guest CPUID masking, and SMT sibling
//! core-isolation checks (Batch 48B).
//!
//! Zero `alloc`, `#![no_std]`, host-testable.

use crate::affinity::{CorePartition, CoreRole};

/// Extended Feature Enable Register (`EFER`).
pub const MSR_EFER: u32 = 0xC000_0080;
/// `EFER.AutoIBRS` (bit 21, AMD Zen 4+).
pub const EFER_AUTO_IBRS: u64 = 1 << 21;

/// Speculation Control MSR (`IA32_SPEC_CTRL`).
pub const MSR_IA32_SPEC_CTRL: u32 = 0x0000_0048;
/// `IA32_SPEC_CTRL.IBRS` (bit 0) — mutually exclusive with `EFER.AutoIBRS` on AMD.
pub const SPEC_CTRL_IBRS: u64 = 1 << 0;
/// `IA32_SPEC_CTRL.STIBP` (bit 1) — Single Thread Indirect Branch Predictors.
pub const SPEC_CTRL_STIBP: u64 = 1 << 1;

/// Indirect Branch Prediction Command MSR (`IA32_PRED_CMD`).
pub const MSR_IA32_PRED_CMD: u32 = 0x0000_0049;
/// `IA32_PRED_CMD.IBPB` (bit 0) — Indirect Branch Prediction Barrier.
pub const PRED_CMD_IBPB: u64 = 1 << 0;

/// CPUID `0x8000_0008` EBX feature bits (AMD APM Vol. 3).
pub const EXT8_EBX_IBPB: u32 = 1 << 12;
pub const EXT8_EBX_IBRS: u32 = 1 << 14;
pub const EXT8_EBX_STIBP: u32 = 1 << 15;
pub const EXT8_EBX_STIBP_ALWAYS_ON: u32 = 1 << 17;

/// CPUID `0x8000_0021` EAX feature bit 8: `AUTO_IBRS`.
pub const EXT21_EAX_AUTO_IBRS: u32 = 1 << 8;

/// Host-only speculation/MSR control bits to strip from guest CPUID leaf `0x0000_0007` subleaf 0
/// `EDX`: `MD_CLEAR` (10), `IBRS_IBPB` (26), `STIBP` (27), `L1D_FLUSH` (28),
/// `IA32_ARCH_CAPABILITIES` (29), `IA32_CORE_CAPABILITIES` (30), `SSBD` (31).
pub const GUEST_STRIP_LEAF7_EDX: u32 =
    (1 << 10) | (1 << 26) | (1 << 27) | (1 << 28) | (1 << 29) | (1 << 30) | (1 << 31);

/// Host-only speculation/MSR control bits to strip from guest CPUID leaf `0x8000_0008` `EBX`:
/// `IBPB` (12), `IBRS` (14), `STIBP` (15), `IBRS_ALWAYS_ON` (16), `STIBP_ALWAYS_ON` (17),
/// `IBRS_PREFERRED` (18), `IBRS_SAME_MODE` (19), `PPIN` (23), `SSBD` (24), `VIRT_SSBD` (25),
/// `CPPC` (27), `PSFD` (28), `IBPB_RET` (30).
pub const GUEST_STRIP_EXT8_EBX: u32 = (1 << 12)
    | (1 << 14)
    | (1 << 15)
    | (1 << 16)
    | (1 << 17)
    | (1 << 18)
    | (1 << 19)
    | (1 << 23)
    | (1 << 24)
    | (1 << 25)
    | (1 << 27)
    | (1 << 28)
    | (1 << 30);

/// Safe non-MSR behavioral bits allowed in guest CPUID leaf `0x8000_0021` `EAX`:
/// `NO_NESTED_DATA_BP` (0), `LFENCE_ALWAYS_SERIALIZING` (2), `NULL_SEL_CLR_BASE` (6).
/// Everything else (notably `AUTO_IBRS` bit 8 and host-only MSR flags) is stripped.
pub const GUEST_ALLOW_EXT21_EAX: u32 = (1 << 0) | (1 << 2) | (1 << 6);

/// Decoded host CPU speculation-control and SMT capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpecCaps {
    pub is_amd: bool,
    pub ibpb: bool,
    pub ibrs: bool,
    pub stibp: bool,
    pub stibp_always_on: bool,
    pub auto_ibrs: bool,
    pub smt: bool,
}

impl SpecCaps {
    /// Decode speculation-control capabilities from host CPUID registers and SMT thread count.
    pub const fn decode(
        is_amd: bool,
        ext8_ebx: u32,
        ext21_eax: u32,
        threads_per_core: u32,
    ) -> Self {
        Self {
            is_amd,
            ibpb: (ext8_ebx & EXT8_EBX_IBPB) != 0,
            ibrs: (ext8_ebx & EXT8_EBX_IBRS) != 0,
            stibp: (ext8_ebx & EXT8_EBX_STIBP) != 0,
            stibp_always_on: (ext8_ebx & EXT8_EBX_STIBP_ALWAYS_ON) != 0,
            auto_ibrs: is_amd && (ext21_eax & EXT21_EAX_AUTO_IBRS) != 0,
            smt: threads_per_core > 1,
        }
    }

    /// True when `EFER.AutoIBRS` (bit 21) should be enabled on every host core.
    pub const fn enable_auto_ibrs(&self) -> bool {
        self.is_amd && self.auto_ibrs
    }

    /// True when `IA32_SPEC_CTRL.STIBP` (bit 1) should be enabled on every host core.
    pub const fn enable_stibp(&self) -> bool {
        self.smt && self.stibp
    }

    /// True when `WRMSR IA32_PRED_CMD = 1` (`IBPB`) is safe to execute on untrusted guest VM-exit.
    pub const fn enable_ibpb(&self) -> bool {
        self.ibpb
    }

    /// Compute the new `IA32_SPEC_CTRL` value from `current`, or `None` if `IA32_SPEC_CTRL`
    /// should not be touched on this CPU.
    ///
    /// When `EFER.AutoIBRS` is enabled on AMD, `IA32_SPEC_CTRL.IBRS` (bit 0) must stay clear.
    pub const fn next_spec_ctrl(&self, current: u64) -> Option<u64> {
        if !self.enable_stibp() {
            return None;
        }
        let mut next = current | SPEC_CTRL_STIBP;
        if self.enable_auto_ibrs() {
            next &= !SPEC_CTRL_IBRS;
        }
        Some(next)
    }

    /// Compute the new `EFER` value from `current`, or `None` if `EFER.AutoIBRS` is unavailable.
    pub const fn next_efer(&self, current: u64) -> Option<u64> {
        if !self.enable_auto_ibrs() {
            return None;
        }
        Some(current | EFER_AUTO_IBRS)
    }
}

/// True when CPUID leaf 0 `(ebx, edx, ecx)` matches `"AuthenticAMD"`.
pub const fn is_amd_vendor(ebx: u32, edx: u32, ecx: u32) -> bool {
    ebx == 0x6874_7541 && edx == 0x6974_6E65 && ecx == 0x444D_4163
}

/// Decode AMD CPUID leaf `0x8000_001E` (`eax` = Extended APIC ID, `ebx[15:8]` = ThreadsPerCore - 1).
/// Returns `(threads_per_core, physical_core_key)`.
pub const fn decode_smt_leaf_8000_001e(eax: u32, ebx: u32) -> (u32, u32) {
    let threads = ((ebx >> 8) & 0xFF) + 1;
    let shift = if threads > 1 {
        32 - (threads - 1).leading_zeros()
    } else {
        0
    };
    let core_key = if shift >= 32 { 0 } else { eax >> shift };
    (threads, core_key)
}

/// Decode CPUID leaf `0x0B` subleaf 0 (SMT level).
/// Returns `Some((threads_per_core, physical_core_key))` when level type is SMT (`1`) and `ebx > 0`.
pub const fn decode_smt_leaf_0b(eax: u32, ebx: u32, ecx: u32, edx: u32) -> Option<(u32, u32)> {
    let level_type = (ecx >> 8) & 0xFF;
    let threads = ebx & 0xFFFF;
    if level_type != 1 || threads == 0 {
        return None;
    }
    let shift = eax & 0x1F;
    let core_key = if shift >= 32 { 0 } else { edx >> shift };
    Some((threads, core_key))
}

/// An SMT sibling collision where a guest vCPU shares a physical core with `dom0` or a service
/// domain (`sys-*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmtConflict {
    pub role: CoreRole,
    pub trusted_cpu: u32,
    pub guest_cpu: u32,
    pub physical_core: u32,
}

/// Inspect `part` against per-CPU `core_keys` (indexed by logical `cpu_id`) and write every
/// SMT sibling collision between `dom0`/service cores and guest cores into `out`.
///
/// Returns the number of conflicts written (always `0` when `!smt`).
pub fn find_smt_conflicts(
    part: &CorePartition,
    core_keys: &[u32],
    smt: bool,
    out: &mut [SmtConflict],
) -> usize {
    if !smt || core_keys.is_empty() || out.is_empty() {
        return 0;
    }
    let dom0_idx = part.dom0_cpu as usize;
    let svc_idx = part.service_cpu as usize;
    let mut n = 0usize;
    let mut slot = 0u32;
    while slot < part.guest_count {
        let g = part.guest_cpu_at(slot);
        let g_idx = g as usize;
        if g_idx < core_keys.len() {
            let g_core = core_keys[g_idx];
            if dom0_idx < core_keys.len() && g != part.dom0_cpu && core_keys[dom0_idx] == g_core {
                if n < out.len() {
                    out[n] = SmtConflict {
                        role: CoreRole::Dom0,
                        trusted_cpu: part.dom0_cpu,
                        guest_cpu: g,
                        physical_core: g_core,
                    };
                    n += 1;
                }
            }
            if svc_idx < core_keys.len()
                && part.service_cpu != part.dom0_cpu
                && g != part.service_cpu
                && core_keys[svc_idx] == g_core
            {
                if n < out.len() {
                    out[n] = SmtConflict {
                        role: CoreRole::Service,
                        trusted_cpu: part.service_cpu,
                        guest_cpu: g,
                        physical_core: g_core,
                    };
                    n += 1;
                }
            }
        }
        slot += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zen4_bare_metal_caps_enable_auto_ibrs_ibpb_and_stibp() {
        let ext8_ebx = EXT8_EBX_IBPB | EXT8_EBX_IBRS | EXT8_EBX_STIBP | EXT8_EBX_STIBP_ALWAYS_ON;
        let caps = SpecCaps::decode(true, ext8_ebx, EXT21_EAX_AUTO_IBRS, 2);
        assert!(caps.enable_ibpb());
        assert!(caps.enable_auto_ibrs());
        assert!(caps.enable_stibp());
        assert!(caps.smt);
        assert_eq!(caps.next_efer(0x0D01), Some(0x0D01 | EFER_AUTO_IBRS));
        // AutoIBRS is mutually exclusive with IA32_SPEC_CTRL.IBRS (bit 0).
        assert_eq!(caps.next_spec_ctrl(SPEC_CTRL_IBRS), Some(SPEC_CTRL_STIBP));
    }

    #[test]
    fn qemu_tcg_without_spec_flags_touches_no_msrs() {
        let caps = SpecCaps::decode(true, 0, 0, 1);
        assert!(!caps.enable_ibpb());
        assert!(!caps.enable_auto_ibrs());
        assert!(!caps.enable_stibp());
        assert!(!caps.smt);
        assert_eq!(caps.next_efer(0x0D01), None);
        assert_eq!(caps.next_spec_ctrl(0), None);
    }

    #[test]
    fn non_amd_cpu_never_enables_amd_auto_ibrs() {
        let caps = SpecCaps::decode(
            false,
            EXT8_EBX_IBPB | EXT8_EBX_STIBP,
            EXT21_EAX_AUTO_IBRS,
            2,
        );
        assert!(!caps.enable_auto_ibrs());
        assert!(caps.enable_ibpb());
        assert!(caps.enable_stibp());
        // Without AutoIBRS, preserve existing IA32_SPEC_CTRL bits while setting STIBP.
        assert_eq!(
            caps.next_spec_ctrl(SPEC_CTRL_IBRS),
            Some(SPEC_CTRL_IBRS | SPEC_CTRL_STIBP)
        );
    }

    #[test]
    fn smt_leaf_decoders_extract_threads_and_physical_core() {
        // AMD 0x8000_001E: 2 threads/core (EBX[15:8]=1), APIC IDs 0,1 -> core 0; 2,3 -> core 1.
        assert_eq!(decode_smt_leaf_8000_001e(0, 1 << 8), (2, 0));
        assert_eq!(decode_smt_leaf_8000_001e(1, 1 << 8), (2, 0));
        assert_eq!(decode_smt_leaf_8000_001e(2, (1 << 8) | 1), (2, 1));
        assert_eq!(decode_smt_leaf_8000_001e(3, (1 << 8) | 1), (2, 1));
        // 1 thread/core (EBX[15:8]=0): no shift.
        assert_eq!(decode_smt_leaf_8000_001e(3, 3), (1, 3));

        // Leaf 0x0B subleaf 0: level_type=1 (SMT), threads=2, shift=1.
        assert_eq!(decode_smt_leaf_0b(1, 2, 1 << 8, 0), Some((2, 0)));
        assert_eq!(decode_smt_leaf_0b(1, 2, 1 << 8, 1), Some((2, 0)));
        assert_eq!(decode_smt_leaf_0b(1, 2, 1 << 8, 2), Some((2, 1)));
        // Level type 2 (Core) or ebx=0 returns None.
        assert_eq!(decode_smt_leaf_0b(1, 2, 2 << 8, 0), None);
        assert_eq!(decode_smt_leaf_0b(1, 0, 1 << 8, 0), None);
    }

    #[test]
    fn smt_conflict_detection_flags_only_guest_siblings_of_trusted_cores() {
        // Interleaved 4-CPU SMT: CPUs 0,1 = core 0 (dom0 + svc), CPUs 2,3 = core 1 (guests).
        // No guest shares a physical core with dom0 or svc.
        let p4 = CorePartition::for_cpus(4);
        let mut out = [SmtConflict {
            role: CoreRole::Dom0,
            trusted_cpu: 0,
            guest_cpu: 0,
            physical_core: 0,
        }; 8];
        assert_eq!(find_smt_conflicts(&p4, &[0, 0, 1, 1], true, &mut out), 0);

        // Non-interleaved 4-CPU SMT: CPUs 0,2 = core 0; CPUs 1,3 = core 1.
        // Guest CPU 2 is an SMT sibling of dom0 (CPU 0); guest CPU 3 is a sibling of svc (CPU 1).
        let n = find_smt_conflicts(&p4, &[0, 1, 0, 1], true, &mut out);
        assert_eq!(n, 2);
        assert_eq!(
            out[0],
            SmtConflict {
                role: CoreRole::Dom0,
                trusted_cpu: 0,
                guest_cpu: 2,
                physical_core: 0
            }
        );
        assert_eq!(
            out[1],
            SmtConflict {
                role: CoreRole::Service,
                trusted_cpu: 1,
                guest_cpu: 3,
                physical_core: 1
            }
        );

        // Non-SMT never reports conflicts.
        assert_eq!(find_smt_conflicts(&p4, &[0, 1, 0, 1], false, &mut out), 0);

        // 2-CPU SMT fallback: dom0=0 (core 0), guest/svc=1 (core 0) -> flags dom0 conflict.
        let p2 = CorePartition::for_cpus(2);
        let n2 = find_smt_conflicts(&p2, &[0, 0], true, &mut out);
        assert_eq!(n2, 1);
        assert_eq!(out[0].role, CoreRole::Dom0);
        assert_eq!(out[0].guest_cpu, 1);
    }
}
