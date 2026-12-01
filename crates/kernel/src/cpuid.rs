//! `VMEXIT_CPUID` and safe `VMEXIT_MSR` handling for guest domains.

use core::arch::x86_64::{__cpuid, __cpuid_count, _rdtsc, CpuidResult};

use crate::domain::Domain;
use crate::hypercall::Outcome;

const HV_SIG: u32 = u32::from_le_bytes(*b"Hvos");
const HV_IFACE: u32 = u32::from_le_bytes(*b"HV#1");

/// Compute the CPUID result a guest sees for `(leaf, subleaf)`.
pub fn emulate(leaf: u32, subleaf: u32) -> CpuidResult {
    match leaf {
        0x0000_0000 => {
            // SAFETY: CPUID is available on every x86-64 CPU and has no side effects.
            let mut r = unsafe { __cpuid(0) };
            r.eax = r.eax.min(0x0D);
            r
        }
        0x0000_0001 => {
            // SAFETY: as above.
            let mut r = unsafe { __cpuid(1) };
            r.ecx |= 1 << 31; // hypervisor present
            r.ecx &= !(1 << 5); // no VMX
            r
        }
        0x4000_0000 => CpuidResult {
            eax: 0x4000_0001,
            ebx: HV_SIG,
            ecx: HV_SIG,
            edx: HV_SIG,
        },
        0x4000_0001 => CpuidResult {
            eax: HV_IFACE,
            ebx: 0,
            ecx: 0,
            edx: 0,
        },
        0x4000_0002..=0x4FFF_FFFF => CpuidResult {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        },
        0x8000_0001 => {
            // SAFETY: as above.
            let mut r = unsafe { __cpuid(0x8000_0001) };
            r.ecx &= !(1 << 2); // no SVM: guests must not attempt nested VMRUN
            r
        }
        _ => {
            // SAFETY: as above.
            unsafe { __cpuid_count(leaf, subleaf) }
        }
    }
}

/// Handle `VMEXIT_CPUID`: results go to guest RAX/RBX/RCX/RDX, RIP advances via nRIP.
pub fn handle_cpuid(d: &mut Domain) -> Outcome {
    let leaf = d.vcpu.rax() as u32;
    let sub = d.vcpu.regs.rcx as u32;
    let r = emulate(leaf, sub);
    d.vcpu.set_rax(r.eax as u64);
    d.vcpu.regs.rbx = r.ebx as u64;
    d.vcpu.regs.rcx = r.ecx as u64;
    d.vcpu.regs.rdx = r.edx as u64;
    // SAFETY: NPT guests use nRIP; advance_rip refuses the unsafe fallback then.
    if unsafe { d.vcpu.advance_rip() } {
        Outcome::Resume
    } else {
        Outcome::Fatal
    }
}

/// Safe rdmsr values; `None` means the MSR is not allowed.
fn read_msr(d: &Domain, msr: u32) -> Option<u64> {
    let v = d.vcpu.view();
    match msr {
        0x10 => Some(_rdtsc_wrapper()),
        0xC000_0080 => Some(v.u64_at(svm_defs::OFF_EFER)),
        0xC000_0100 => Some(v.u64_at(svm_defs::OFF_FS + 8)),
        0xC000_0101 => Some(v.u64_at(svm_defs::OFF_GS + 8)),
        0xC000_0102 => Some(v.u64_at(svm_defs::OFF_KERNEL_GS_BASE)),
        _ => None,
    }
}

fn _rdtsc_wrapper() -> u64 {
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    unsafe { _rdtsc() }
}

/// Handle `VMEXIT_MSR`: allowed reads are emulated; everything else injects `#GP(0)`.
pub fn handle_msr(d: &mut Domain, info1: u64) -> Outcome {
    let msr = d.vcpu.regs.rcx as u32;
    if info1 == 0 {
        if let Some(val) = read_msr(d, msr) {
            d.vcpu.set_rax(val & 0xFFFF_FFFF);
            d.vcpu.regs.rdx = val >> 32;
            // SAFETY: NPT guests use nRIP; advance_rip refuses the unsafe fallback then.
            return if unsafe { d.vcpu.advance_rip() } {
                Outcome::Resume
            } else {
                Outcome::Fatal
            };
        }
    }
    // Disallowed read or any write: #GP(0), RIP not advanced.
    d.vcpu.view().set_u64(
        svm_defs::OFF_EVENT_INJ,
        svm_defs::event_inj(13, svm_defs::EVT_EXCEPTION, Some(0)),
    );
    Outcome::Resume
}
