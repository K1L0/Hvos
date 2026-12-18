//! Host CPU speculation-control mitigations and SMT sibling awareness (Batch 48B).
//!
//! Probes AMD Zen 4 / x86-64 speculation-control CPUID leaves (`0x8000_0008` EBX, `0x8000_0021`
//! EAX) and SMT topology (`0x8000_001E` / `0x0B`), enables `EFER.AutoIBRS` and
//! `IA32_SPEC_CTRL.STIBP` on every host CPU core where supported, gates `IBPB` on untrusted
//! guest VM-exits, and warns if static core pinning shares a physical SMT core between `dom0`/
//! service domains and guest vCPUs.

use core::arch::x86_64::{__cpuid, __cpuid_count};
use core::sync::atomic::{AtomicBool, Ordering};

use arch_x86_64::cpu::{rdmsr, wrmsr};
use hv_abi::affinity::{CorePartition, CoreRole};
use hv_abi::spec::{
    self, MSR_EFER, MSR_IA32_SPEC_CTRL, SmtConflict, SpecCaps, decode_smt_leaf_0b,
    decode_smt_leaf_8000_001e, find_smt_conflicts, is_amd_vendor,
};

static ENABLE_IBPB: AtomicBool = AtomicBool::new(false);
static ENABLE_AUTO_IBRS: AtomicBool = AtomicBool::new(false);
static ENABLE_STIBP: AtomicBool = AtomicBool::new(false);
static HAS_SMT: AtomicBool = AtomicBool::new(false);

/// Probe `(threads_per_core, physical_core_key)` on the calling CPU via CPUID `0x8000_001E`
/// (AMD TopoExt) or `0x0B` (Extended Topology Enumeration), falling back to `(1, fallback_apic)`.
pub fn probe_this_cpu_smt(fallback_apic: u32) -> (u32, u32) {
    // SAFETY: CPUID is available on every x86-64 CPU and has no side effects.
    let basic0 = unsafe { __cpuid(0) };
    let is_amd = is_amd_vendor(basic0.ebx, basic0.edx, basic0.ecx);
    // SAFETY: as above.
    let ext_max = unsafe { __cpuid(0x8000_0000) }.eax;

    if is_amd && ext_max >= 0x8000_001E {
        // SAFETY: as above; `ext_max >= 0x8000_001E` guarantees leaf `0x8000_0001` exists.
        let ext1 = unsafe { __cpuid(0x8000_0001) };
        if ext1.ecx & (1 << 22) != 0 {
            // SAFETY: TopoExt is advertised and `ext_max >= 0x8000_001E`.
            let ext1e = unsafe { __cpuid(0x8000_001E) };
            return decode_smt_leaf_8000_001e(ext1e.eax, ext1e.ebx);
        }
    }
    if basic0.eax >= 0x0B {
        // SAFETY: `basic0.eax >= 0x0B` guarantees leaf `0x0B` exists.
        let l0b = unsafe { __cpuid_count(0x0B, 0) };
        if let Some(pair) = decode_smt_leaf_0b(l0b.eax, l0b.ebx, l0b.ecx, l0b.edx) {
            return pair;
        }
    }
    (1, fallback_apic)
}

/// Probe host CPU speculation capabilities on the BSP, apply mitigations on the BSP, and print
/// the boot summary line `[sec] spec: ibpb=<0|1> auto_ibrs=<0|1> stibp=<0|1> smt=<0|1>`.
pub fn init_bsp() {
    // SAFETY: CPUID is available on every x86-64 CPU and has no side effects.
    let basic0 = unsafe { __cpuid(0) };
    let is_amd = is_amd_vendor(basic0.ebx, basic0.edx, basic0.ecx);
    // SAFETY: as above.
    let ext_max = unsafe { __cpuid(0x8000_0000) }.eax;
    let ext8_ebx = if ext_max >= 0x8000_0008 {
        // SAFETY: `ext_max >= 0x8000_0008`.
        unsafe { __cpuid(0x8000_0008) }.ebx
    } else {
        0
    };
    let ext21_eax = if is_amd && ext_max >= 0x8000_0021 {
        // SAFETY: AMD CPU with `ext_max >= 0x8000_0021`.
        unsafe { __cpuid(0x8000_0021) }.eax
    } else {
        0
    };
    let (threads_per_core, _) = probe_this_cpu_smt(0);
    let caps = SpecCaps::decode(is_amd, ext8_ebx, ext21_eax, threads_per_core);

    ENABLE_IBPB.store(caps.enable_ibpb(), Ordering::Release);
    ENABLE_AUTO_IBRS.store(caps.enable_auto_ibrs(), Ordering::Release);
    ENABLE_STIBP.store(caps.enable_stibp(), Ordering::Release);
    HAS_SMT.store(caps.smt, Ordering::Release);

    apply_this_cpu();

    arch_x86_64::serial_println!(
        "[sec] spec: ibpb={} auto_ibrs={} stibp={} smt={}",
        u8::from(caps.enable_ibpb()),
        u8::from(caps.enable_auto_ibrs()),
        u8::from(caps.enable_stibp()),
        u8::from(caps.smt),
    );
    crate::fb::early_log_args(format_args!(
        "[sec] spec: ibpb={} auto_ibrs={} stibp={} smt={}",
        u8::from(caps.enable_ibpb()),
        u8::from(caps.enable_auto_ibrs()),
        u8::from(caps.enable_stibp()),
        u8::from(caps.smt),
    ));
}

/// Apply CPUID-guarded speculation mitigations (`EFER.AutoIBRS` and `IA32_SPEC_CTRL.STIBP`) on
/// the calling host CPU core (BSP and every AP). Never touches an MSR unless CPUID confirmed it.
pub fn apply_this_cpu() {
    let auto_ibrs = ENABLE_AUTO_IBRS.load(Ordering::Acquire);
    let stibp = ENABLE_STIBP.load(Ordering::Acquire);

    if auto_ibrs {
        // SAFETY: EFER (0xC000_0080) exists on every x86-64 CPU, and `ENABLE_AUTO_IBRS` is only
        // set when AMD CPUID 0x8000_0021 EAX[8] (`AUTO_IBRS`) was confirmed on this host.
        unsafe {
            let cur = rdmsr(MSR_EFER);
            wrmsr(MSR_EFER, cur | spec::EFER_AUTO_IBRS);
        }
    }

    if stibp {
        // SAFETY: `ENABLE_STIBP` is only set when host CPUID 0x8000_0008 EBX[15] (`STIBP`) was
        // confirmed, guaranteeing `IA32_SPEC_CTRL` (0x48) is readable/writable with bit 1 valid.
        // Clearing bit 0 (`IBRS`) when `AutoIBRS` is active maintains AMD architectural validity.
        unsafe {
            let mut val = rdmsr(MSR_IA32_SPEC_CTRL) | spec::SPEC_CTRL_STIBP;
            if auto_ibrs {
                val &= !spec::SPEC_CTRL_IBRS;
            }
            wrmsr(MSR_IA32_SPEC_CTRL, val);
        }
    }
}

/// True when host CPUID confirmed `IA32_PRED_CMD` / `IBPB` support (`0x8000_0008` EBX[12]).
#[inline]
pub fn ibpb_enabled() -> bool {
    ENABLE_IBPB.load(Ordering::Relaxed)
}

/// Check whether static asymmetric core pinning places `dom0` or service domains as SMT siblings
/// of a guest vCPU and log `[sec] smt:` warnings if any collision is detected.
pub fn check_smt_partition(part: &CorePartition, core_keys: &[u32]) {
    let smt = HAS_SMT.load(Ordering::Acquire);
    if !smt {
        return;
    }
    let stibp = u8::from(ENABLE_STIBP.load(Ordering::Acquire));
    let mut conflicts = [SmtConflict {
        role: CoreRole::Dom0,
        trusted_cpu: 0,
        guest_cpu: 0,
        physical_core: 0,
    }; arch_x86_64::acpi::MAX_CPUS];
    let n = find_smt_conflicts(part, core_keys, smt, &mut conflicts);
    for c in &conflicts[..n] {
        arch_x86_64::serial_println!(
            "[sec] smt: warning: {} cpu={} shares physical core {} with guest cpu={} (stibp={})",
            c.role.as_str(),
            c.trusted_cpu,
            c.physical_core,
            c.guest_cpu,
            stibp,
        );
        crate::fb::early_log_warn(format_args!(
            "[sec] smt: warning: {} cpu={} shares core {} with guest cpu={} (stibp={})",
            c.role.as_str(),
            c.trusted_cpu,
            c.physical_core,
            c.guest_cpu,
            stibp,
        ));
    }
}
