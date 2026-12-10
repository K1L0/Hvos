//! Per-domain guest MSR emulation (card 11.1).

use crate::domain::Domain;
use crate::hypercall::Outcome;

pub const IA32_APIC_BASE: u32 = 0x1B;
pub const IA32_MTRRCAP: u32 = 0xFE;
pub const IA32_MISC_ENABLE: u32 = 0x1A0;
pub const IA32_PAT: u32 = 0x277;
pub const IA32_MTRR_DEF_TYPE: u32 = 0x2FF;
pub const MSR_STAR: u32 = 0xC000_0081;
pub const MSR_LSTAR: u32 = 0xC000_0082;
pub const MSR_CSTAR: u32 = 0xC000_0083;
pub const MSR_SFMASK: u32 = 0xC000_0084;
pub const MSR_FS_BASE: u32 = 0xC000_0100;
pub const MSR_GS_BASE: u32 = 0xC000_0101;
pub const MSR_KERNEL_GS_BASE: u32 = 0xC000_0102;
pub const MSR_TSC_AUX: u32 = 0xC000_0103;

/// Software-visible MSR state of one guest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestMsrs {
    pub apic_base: u64,
    pub misc_enable: u64,
    pub pat: u64,
    pub mtrr_def_type: u64,
    pub star: u64,
    pub lstar: u64,
    pub cstar: u64,
    pub sfmask: u64,
    pub fs_base: u64,
    pub gs_base: u64,
    pub kernel_gs_base: u64,
    pub tsc_aux: u64,
}

impl GuestMsrs {
    pub const fn new() -> Self {
        GuestMsrs {
            apic_base: 0xFEE0_0900,
            misc_enable: 0x1,
            pat: 0x0007_0406_0007_0406,
            mtrr_def_type: 0x0000_0C06,
            star: 0,
            lstar: 0,
            cstar: 0,
            sfmask: 0,
            fs_base: 0,
            gs_base: 0,
            kernel_gs_base: 0,
            tsc_aux: 0,
        }
    }

    /// Value of `msr`; unimplemented MSRs read as zero.
    pub fn read_msr(&self, msr: u32) -> u64 {
        match msr {
            IA32_APIC_BASE => self.apic_base,
            IA32_MTRRCAP => 0,
            IA32_MISC_ENABLE => self.misc_enable,
            IA32_PAT => self.pat,
            IA32_MTRR_DEF_TYPE => self.mtrr_def_type,
            MSR_STAR => self.star,
            MSR_LSTAR => self.lstar,
            MSR_CSTAR => self.cstar,
            MSR_SFMASK => self.sfmask,
            MSR_FS_BASE => self.fs_base,
            MSR_GS_BASE => self.gs_base,
            MSR_KERNEL_GS_BASE => self.kernel_gs_base,
            MSR_TSC_AUX => self.tsc_aux,
            _ => 0,
        }
    }

    /// Store `val` into `msr`; read-only and unimplemented MSRs ignore the write.
    pub fn write_msr(&mut self, msr: u32, val: u64) {
        match msr {
            IA32_APIC_BASE => self.apic_base = val,
            IA32_MISC_ENABLE => self.misc_enable = val,
            IA32_PAT => self.pat = val,
            IA32_MTRR_DEF_TYPE => self.mtrr_def_type = val,
            MSR_STAR => self.star = val,
            MSR_LSTAR => self.lstar = val,
            MSR_CSTAR => self.cstar = val,
            MSR_SFMASK => self.sfmask = val,
            MSR_FS_BASE => self.fs_base = val,
            MSR_GS_BASE => self.gs_base = val,
            MSR_KERNEL_GS_BASE => self.kernel_gs_base = val,
            MSR_TSC_AUX => self.tsc_aux = val,
            _ => {}
        }
    }
}

impl Default for GuestMsrs {
    fn default() -> Self {
        Self::new()
    }
}

/// VMCB save-area offset of the MSRs that hardware context-switches for the guest.
fn vmcb_off(msr: u32) -> Option<usize> {
    Some(match msr {
        MSR_STAR => svm_defs::OFF_STAR,
        MSR_LSTAR => svm_defs::OFF_LSTAR,
        MSR_CSTAR => svm_defs::OFF_CSTAR,
        MSR_SFMASK => svm_defs::OFF_SFMASK,
        MSR_FS_BASE => svm_defs::OFF_FS + 8,
        MSR_GS_BASE => svm_defs::OFF_GS + 8,
        MSR_KERNEL_GS_BASE => svm_defs::OFF_KERNEL_GS_BASE,
        _ => return None,
    })
}

/// Handle `VMEXIT_MSR` (info1: 0 = rdmsr, 1 = wrmsr). RIP advances via nRIP.
pub fn handle_msr(d: &mut Domain, info1: u64) -> Outcome {
    let msr = d.vcpu.regs.rcx as u32;
    if info1 == 0 {
        let val = match msr {
            0x10 => {
                // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
                unsafe { core::arch::x86_64::_rdtsc() }
            }
            0xC000_0080 => d.vcpu.view().u64_at(svm_defs::OFF_EFER),
            vlapic::MSR_X2APIC_ICR => {
                ((d.vlapic.icr_high as u64) << 32)
                    | ((d.vlapic.icr_low & !vlapic::ICR_DELIVERY_STATUS) as u64)
            }
            _ => {
                // The VMCB is authoritative: SYSCALL/SWAPGS may have changed these.
                if let Some(off) = vmcb_off(msr) {
                    d.msrs.write_msr(msr, d.vcpu.view().u64_at(off));
                }
                d.msrs.read_msr(msr)
            }
        };
        d.vcpu.set_rax(val & 0xFFFF_FFFF);
        d.vcpu.regs.rdx = val >> 32;
    } else {
        let val = (d.vcpu.regs.rdx << 32) | (d.vcpu.rax() & 0xFFFF_FFFF);
        match msr {
            // TSC is not guest-writable (#GP(0), RIP unchanged).
            0x10 => {
                d.vcpu.view().set_u64(
                    svm_defs::OFF_EVENT_INJ,
                    svm_defs::event_inj(13, svm_defs::EVT_EXCEPTION, Some(0)),
                );
                return Outcome::Resume;
            }
            // EFER: a real kernel sets SCE and NXE early. SVME stays set in the VMCB (VMRUN
            // requires it) and LMA is hardware-owned; any other bit is reserved here (#GP).
            0xC000_0080 => {
                const SCE: u64 = 1 << 0;
                const LME: u64 = 1 << 8;
                const LMA: u64 = 1 << 10;
                const NXE: u64 = 1 << 11;
                const SVME: u64 = 1 << 12;
                const FFXSR: u64 = 1 << 14;
                let mut v = d.vcpu.view();
                if val & !(SCE | LME | LMA | NXE | SVME | FFXSR) != 0 {
                    v.set_u64(
                        svm_defs::OFF_EVENT_INJ,
                        svm_defs::event_inj(13, svm_defs::EVT_EXCEPTION, Some(0)),
                    );
                    return Outcome::Resume;
                }
                let old = v.u64_at(svm_defs::OFF_EFER);
                v.set_u64(
                    svm_defs::OFF_EFER,
                    (val & (SCE | LME | NXE | FFXSR)) | SVME | (old & LMA),
                );
            }
            vlapic::MSR_X2APIC_ICR => {
                let req = d.vlapic.x2apic_write_icr(val);
                let _g = if d.nr_vcpus > 1 {
                    Some(crate::domain::lock_dev(d.id))
                } else {
                    None
                };
                d.deliver_ipi(req);
            }
            _ => {
                d.msrs.write_msr(msr, val);
                if let Some(off) = vmcb_off(msr) {
                    d.vcpu.view().set_u64(off, val);
                }
            }
        }
    }
    // SAFETY: NPT guests use nRIP; advance_rip refuses the unsafe fallback then.
    if unsafe { d.vcpu.advance_rip() } {
        Outcome::Resume
    } else {
        Outcome::Fatal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_fallback() {
        let mut m = GuestMsrs::new();
        assert_eq!(m.read_msr(IA32_APIC_BASE), 0xFEE0_0900);
        assert_eq!(m.read_msr(IA32_MTRRCAP), 0);
        assert_eq!(m.read_msr(0x1234_5678), 0);
        m.write_msr(0x1234_5678, 5);
        m.write_msr(MSR_LSTAR, 0xFFFF_8000_0000_1000);
        assert_eq!(m.read_msr(MSR_LSTAR), 0xFFFF_8000_0000_1000);
    }
}
