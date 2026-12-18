//! `VMEXIT_CPUID` and safe `VMEXIT_MSR` handling for guest domains.

#[cfg(not(test))]
use core::arch::x86_64::_rdtsc;
use core::arch::x86_64::{__cpuid, __cpuid_count, CpuidResult};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

#[cfg(not(test))]
use crate::domain::Domain;
#[cfg(not(test))]
use crate::hypercall::Outcome;

/// TSC frequency used when calibration finds no usable source.
pub const TSC_KHZ_FALLBACK: u32 = 2_500_000;
/// Calibrated host TSC frequency in kHz (also the guest-visible one, leaf `0x4000_0010` EAX).
static TSC_KHZ_CAL: AtomicU32 = AtomicU32::new(TSC_KHZ_FALLBACK);
/// True when host CPUID `0x8000_0007` EDX[8] advertises Invariant TSC (card 34.1).
static HOST_INVARIANT_TSC: AtomicBool = AtomicBool::new(false);
/// Calibration source code (`0` = fallback, `1` = pit, `2` = hpet, `3` = cpuid).
static TSC_SOURCE: AtomicU32 = AtomicU32::new(0);
/// XCR0 the host runs with (0 = XSAVE unavailable/unused; guests then stay on FXSAVE).
static HOST_XCR0: AtomicU64 = AtomicU64::new(0);
/// XSAVE area size for `HOST_XCR0` (512 without XSAVE).
static HOST_XSAVE_SIZE: AtomicU32 = AtomicU32::new(512);
/// XCR0 bits guests may enable: x87, SSE, AVX.
const XCR0_GUEST_BITS: u64 = 0b111;

/// Calibrated host TSC frequency in kHz.
pub fn tsc_khz() -> u32 {
    TSC_KHZ_CAL.load(Ordering::Relaxed)
}

/// True when the host advertises invariant TSC (`CPUID 0x8000_0007 EDX[8]`, card 34.1).
pub fn has_invariant_tsc() -> bool {
    HOST_INVARIANT_TSC.load(Ordering::Relaxed)
}

/// Calibration source code (`0` = fallback, `1` = pit, `2` = hpet, `3` = cpuid).
pub fn tsc_source() -> u8 {
    TSC_SOURCE.load(Ordering::Relaxed) as u8
}

/// Query host CPU virtualization capability bitflags (`hv_abi::HW_CPU_*`) and SVM ASID count.
pub fn svm_caps() -> (u32, u32) {
    let mut flags = 0u32;
    let mut asids = 0u32;
    // SAFETY: CPUID is available on every x86-64 CPU and has no side effects.
    let ext_max = unsafe { __cpuid(0x8000_0000) }.eax;
    if ext_max >= 0x8000_0001 {
        // SAFETY: as above.
        let ext1 = unsafe { __cpuid(0x8000_0001) };
        if (ext1.ecx & (1 << 2)) != 0 {
            flags |= hv_abi::HW_CPU_SVM;
        }
    }
    if ext_max >= 0x8000_0007 {
        // SAFETY: as above.
        let ext7 = unsafe { __cpuid(0x8000_0007) };
        if (ext7.edx & (1 << 8)) != 0 {
            flags |= hv_abi::HW_CPU_INVARIANT_TSC;
        }
    }
    if (flags & hv_abi::HW_CPU_SVM) != 0 && ext_max >= 0x8000_000A {
        // SAFETY: as above.
        let exta = unsafe { __cpuid(0x8000_000A) };
        asids = exta.ebx;
        if (exta.edx & (1 << 0)) != 0 {
            flags |= hv_abi::HW_CPU_NPT;
        }
        if (exta.edx & (1 << 3)) != 0 {
            flags |= hv_abi::HW_CPU_NRIPS;
        }
        if (exta.edx & (1 << 13)) != 0 {
            flags |= hv_abi::HW_CPU_AVIC;
        }
    }
    (flags, asids)
}

/// XCR0 value the host runs with (0 when XSAVE is not in use).
pub fn host_xcr0() -> u64 {
    HOST_XCR0.load(Ordering::Relaxed)
}

/// Size in bytes of one per-domain extended-state save area.
pub fn xsave_area_size() -> usize {
    HOST_XSAVE_SIZE.load(Ordering::Relaxed) as usize
}

/// Is `val` a legal guest XCR0 write: x87 set, only host-supported bits, AVX needs SSE.
pub fn xcr0_valid(val: u64, host: u64) -> bool {
    val & 1 != 0 && val & !host == 0 && !(val & 0b100 != 0 && val & 0b010 == 0)
}
/// Guest-visible APIC bus frequency in kHz (leaf `0x4000_0010`, EBX).
pub const APIC_BUS_KHZ: u32 = 1_000_000;

const HV_SIG: u32 = u32::from_le_bytes(*b"Hvos");
const HV_IFACE: u32 = u32::from_le_bytes(*b"HV#1");

/// Best `(EAX denominator, EBX numerator)` for CPUID.15H with a 1 GHz crystal so that
/// `crystal_khz * EBX / EAX` reproduces `khz` within ~1 kHz while `crystal_khz * EBX` stays
/// inside a 32-bit unsigned integer (Linux's native_calibrate_tsc arithmetic).
fn cpuid15_ratio(khz: u32) -> (u32, u32) {
    use core::sync::atomic::{AtomicU32, AtomicU64};
    static CACHE_KEY: AtomicU32 = AtomicU32::new(0);
    static CACHE: AtomicU64 = AtomicU64::new(0);
    let cached = CACHE.load(Ordering::Relaxed);
    if cached != 0 && CACHE_KEY.load(Ordering::Relaxed) == khz {
        return ((cached >> 32) as u32, cached as u32);
    }
    const CRYSTAL_KHZ: u64 = 1_000_000;
    let max_num = (u32::MAX as u64 / CRYSTAL_KHZ) as u32;
    let mut best_err = u32::MAX;
    let mut best_eax = 1u32;
    let mut best_ebx = 1u32;
    let target = u64::from(khz);
    for ebx in 1..=max_num {
        let prod = CRYSTAL_KHZ * u64::from(ebx);
        let center = ((prod + target / 2) / target.max(1)).clamp(1, u64::from(u32::MAX)) as u32;
        for eax in [center.saturating_sub(1), center, center.saturating_add(1)] {
            if eax == 0 {
                continue;
            }
            let val = prod / u64::from(eax);
            let err = val.abs_diff(target) as u32;
            if err < best_err {
                best_err = err;
                best_eax = eax;
                best_ebx = ebx;
                if err == 0 {
                    break;
                }
            }
        }
        if best_err == 0 {
            break;
        }
    }
    CACHE_KEY.store(khz, Ordering::Relaxed);
    CACHE.store(
        (u64::from(best_eax) << 32) | u64::from(best_ebx),
        Ordering::Relaxed,
    );
    (best_eax, best_ebx)
}

/// Compute the CPUID result a guest sees for `(leaf, subleaf)`.
pub fn emulate(leaf: u32, subleaf: u32) -> CpuidResult {
    match leaf {
        0x0000_0000 => {
            // SAFETY: CPUID is available on every x86-64 CPU and has no side effects.
            let mut r = unsafe { __cpuid(0) };
            // Expose up to leaf 0x16 so guests can read the calibrated TSC frequency via
            // CPUID.15H/16H (card 43.0); leaves beyond the host max are emulated below.
            r.eax = 0x16;
            // Linux's native_calibrate_tsc()/cpu_khz_from_cpuid() only trust CPUID 0x15/0x16
            // when the guest sees GenuineIntel. Present that vendor string so guests skip the
            // slow PIT/PM-timer fallback and register the invariant `tsc` clocksource; the
            // guest CPUID feature leaves still describe the real AMD vCPU.
            r.ebx = 0x756e_6547; // "Genu"
            r.edx = 0x4965_6e69; // "ineI"
            r.ecx = 0x6c65_746e; // "ntel"
            r
        }
        0x0000_0001 => {
            // SAFETY: as above.
            let mut r = unsafe { __cpuid(1) };
            r.ecx |= 1 << 31; // hypervisor present
            r.ecx &= !(1 << 5); // no VMX
            r.ecx &= !(1 << 21); // no x2APIC: Linux uses xAPIC MMIO (0xFEE0_0000)
            r.ecx &= !(1 << 24); // no TSC-deadline: guests use the MMIO LAPIC timer
            // XSAVE/AVX only when the host runs with XCR0 enabled (see `host_init`); OSXSAVE
            // mirrors the guest's CR4 and is filled in by `handle_cpuid`.
            r.ecx &= !(1 << 27);
            let host = host_xcr0();
            if host == 0 {
                r.ecx &= !((1 << 26) | (1 << 28) | (1 << 29) | (1 << 12)); // XSAVE AVX F16C FMA
            } else if host & 0b100 == 0 {
                r.ecx &= !((1 << 28) | (1 << 29) | (1 << 12));
            }
            r
        }
        0x0000_000B | 0x0000_0014 => CpuidResult {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        },
        // CPUID.15H reports the core-crystal to TSC ratio. Advertise a 1 GHz crystal (matching
        // the vLAPIC clock so Linux derives the right lapic_timer_period) and an EAX/EBX ratio
        // whose 32-bit product in Linux's native_calibrate_tsc() yields the calibrated host TSC
        // kHz without overflowing (crystal_khz * EBX <= u32::MAX).
        0x0000_0015 => {
            let (eax, ebx) = cpuid15_ratio(tsc_khz());
            CpuidResult {
                eax,
                ebx,
                ecx: 1_000_000_000,
                edx: 0,
            }
        }
        // CPUID.16H base frequency in MHz (fallback for guests that ignore leaf 0x15).
        0x0000_0016 => CpuidResult {
            eax: tsc_khz() / 1000,
            ebx: 0,
            ecx: 0,
            edx: 0,
        },
        0x0000_000D => {
            let host = host_xcr0();
            if host == 0 {
                return CpuidResult {
                    eax: 0,
                    ebx: 0,
                    ecx: 0,
                    edx: 0,
                };
            }
            // SAFETY: as above.
            let mut r = unsafe { __cpuid_count(0x0D, subleaf) };
            match subleaf {
                0 => {
                    r.eax = (r.eax as u64 & host) as u32;
                    r.ecx = xsave_area_size() as u32;
                    r.edx = 0;
                }
                1 => {
                    r.eax &= !((1 << 3) | (1 << 4)); // no XSAVES / XFD (no IA32_XSS)
                    r.ecx = 0;
                    r.edx = 0;
                }
                2 if host & 0b100 != 0 => {}
                _ => {
                    r = CpuidResult {
                        eax: 0,
                        ebx: 0,
                        ecx: 0,
                        edx: 0,
                    }
                }
            }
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
        0x4000_0010 => CpuidResult {
            eax: tsc_khz(),
            ebx: APIC_BUS_KHZ,
            ecx: 0,
            edx: 0,
        },
        0x4000_0002..=0x4000_000F | 0x4000_0011..=0x4FFF_FFFF => CpuidResult {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        },
        0x8000_0001 => {
            // SAFETY: as above.
            let mut r = unsafe { __cpuid(0x8000_0001) };
            r.ecx &= !(1 << 1); // no CmpLegacy
            r.ecx &= !(1 << 2); // no SVM: guests must not attempt nested VMRUN
            r.ecx &= !(1 << 22); // no TopoExt: use MADT + Leaf 1 APIC IDs
            r
        }
        0x8000_0007 => {
            // SAFETY: as above.
            let mut r = unsafe { __cpuid(0x8000_0007) };
            // Invariant TSC (EDX bit 8) is guaranteed by the hypervisor's calibrated host TSC
            // passthrough (card 43.0), even when the nested host CPUID omits the bit.
            r.edx |= 1 << 8;
            r
        }
        0x8000_0008 => {
            // SAFETY: as above.
            let mut r = unsafe { __cpuid(0x8000_0008) };
            // Strip host-only speculation/MSR control bits (IBPB/IBRS/STIBP/SSBD/etc.) so
            // guests never attempt unemulated speculation MSR writes (Batch 48B).
            r.ebx &= !hv_abi::spec::GUEST_STRIP_EXT8_EBX;
            r
        }
        0x8000_001E => CpuidResult {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        },
        0x8000_0021 => {
            // SAFETY: as above; only query leaf 0x8000_0021 if host advertises it.
            let max_ext = unsafe { __cpuid(0x8000_0000) }.eax;
            if max_ext < 0x8000_0021 {
                return CpuidResult {
                    eax: 0,
                    ebx: 0,
                    ecx: 0,
                    edx: 0,
                };
            }
            // SAFETY: `max_ext >= 0x8000_0021`.
            let r = unsafe { __cpuid(0x8000_0021) };
            // Strip AUTO_IBRS (bit 8) and all host-only MSR flags; keep only safe behavioral bits.
            CpuidResult {
                eax: r.eax & hv_abi::spec::GUEST_ALLOW_EXT21_EAX,
                ebx: 0,
                ecx: 0,
                edx: 0,
            }
        }
        7 => {
            if subleaf != 0 {
                return CpuidResult {
                    eax: 0,
                    ebx: 0,
                    ecx: 0,
                    edx: 0,
                };
            }
            // SAFETY: as above (CPUID is always available on SVM-capable CPUs).
            let mut r = unsafe { __cpuid_count(7, 0) };
            r.eax = 0; // only subleaf 0 is exposed
            r.ebx &= !(1 << 9); // ERMS
            r.edx &= !(1 << 4); // FSRM
            // Strip host-only speculation/MSR control flags (MD_CLEAR, IBRS_IBPB, STIBP,
            // L1D_FLUSH, ARCH_CAP, CORE_CAP, SSBD) (Batch 48B).
            r.edx &= !hv_abi::spec::GUEST_STRIP_LEAF7_EDX;
            // No AVX-512 / PKU: XCR0 only ever holds x87, SSE and AVX.
            r.ebx &= !((1 << 16)
                | (1 << 17)
                | (1 << 21)
                | (1 << 26)
                | (1 << 27)
                | (1 << 28)
                | (1 << 30)
                | (1 << 31));
            r.ecx &=
                !((1 << 1) | (1 << 3) | (1 << 4) | (1 << 6) | (1 << 11) | (1 << 12) | (1 << 14));
            r.edx &= !((1 << 2) | (1 << 3) | (1 << 8) | (1 << 23));
            if host_xcr0() & 0b100 == 0 {
                r.ebx &= !(1 << 5); // AVX2
                r.ecx &= !((1 << 9) | (1 << 10)); // VAES, VPCLMULQDQ
            }
            r
        }
        _ => {
            // SAFETY: as above.
            unsafe { __cpuid_count(leaf, subleaf) }
        }
    }
}

/// Guest CR4.OSXSAVE.
pub const CR4_OSXSAVE: u64 = 1 << 18;

/// Boot-time host setup: calibrate the TSC (invariant CPUID 0x15/0x16, else HPET MMIO, else PIT
/// ch2, else 2.5 GHz fallback) and switch on XSAVE with the guest-visible XCR0 subset.
/// Prints `HVOS_TSC_CAL_OK` once.
#[cfg(not(test))]
pub fn host_init(hhdm: u64, hpet_phys: u64) {
    use arch_x86_64::cpu;
    // SAFETY: CPUID is available on every x86-64 CPU and has no side effects.
    let ext_max = unsafe { __cpuid(0x8000_0000) }.eax;
    let inv_tsc = ext_max >= 0x8000_0007 && (unsafe { __cpuid(0x8000_0007) }.edx & (1 << 8)) != 0;
    HOST_INVARIANT_TSC.store(inv_tsc, Ordering::Relaxed);

    let cpuid_khz = cpu::tsc_khz_from_cpuid();
    let hpet_khz =
        if cpuid_khz.is_none() && hpet_phys != 0 && crate::nvme::map_mmio_2m(hhdm, hpet_phys) {
            // SAFETY: `hpet_phys` is from ACPI HPET table and just mapped uncached via HHDM.
            unsafe { cpu::calibrate_tsc_hpet(hhdm, hpet_phys) }
        } else {
            None
        };
    // SAFETY: boot-time, CPL 0, before any guest owns the PIT ports.
    let pit_khz = if cpuid_khz.is_none() && hpet_khz.is_none() {
        unsafe { cpu::calibrate_tsc_pit() }
    } else {
        None
    };

    let (khz, source, src_code) = match (cpuid_khz, hpet_khz, pit_khz) {
        (Some(k), _, _) => (k, "cpuid", 3u32),
        (None, Some(k), _) => (k, "hpet", 2u32),
        (None, None, Some(k)) => (k, "pit", 1u32),
        _ => (TSC_KHZ_FALLBACK, "fallback", 0u32),
    };
    TSC_KHZ_CAL.store(khz, Ordering::Relaxed);
    TSC_SOURCE.store(src_code, Ordering::Relaxed);
    arch_x86_64::serial_println!(
        "HVOS_TSC_CAL_OK khz={} source={} invariant_tsc={}",
        khz,
        source,
        u8::from(inv_tsc)
    );

    // SAFETY: CPUID is available on every x86-64 CPU and has no side effects.
    let has_xsave = unsafe { __cpuid(1) }.ecx & (1 << 26) != 0;
    // SAFETY: as above.
    if !has_xsave || unsafe { __cpuid(0) }.eax < 0x0D {
        return;
    }
    // SAFETY: as above.
    let mut mask = (unsafe { __cpuid_count(0x0D, 0) }.eax as u64 & XCR0_GUEST_BITS) | 1;
    if mask & 0b100 != 0 && mask & 0b010 == 0 {
        mask &= !0b100;
    }
    // SAFETY: XSAVE is supported and `mask` is a subset of the supported XCR0 bits.
    unsafe { cpu::enable_xsave(mask) };
    // SAFETY: as above; EBX is the area size for the XCR0 just programmed.
    let size = unsafe { __cpuid_count(0x0D, 0) }.ebx;
    HOST_XSAVE_SIZE.store(size.max(512), Ordering::Relaxed);
    HOST_XCR0.store(mask, Ordering::Relaxed);
    arch_x86_64::serial_println!("[xsave] host xcr0={:#x} area={} bytes", mask, size);
}

#[cfg(not(test))]
/// Handle `VMEXIT_CPUID`: results go to guest RAX/RBX/RCX/RDX, RIP advances via nRIP.
pub fn handle_cpuid(d: &mut Domain) -> Outcome {
    let leaf = d.vcpu.rax() as u32;
    let sub = d.vcpu.regs.rcx as u32;
    let mut r = emulate(leaf, sub);
    if leaf == 1 {
        if host_xcr0() != 0 {
            let cr4 = d.vcpu.view().u64_at(svm_defs::OFF_CR4);
            if cr4 & CR4_OSXSAVE != 0 {
                r.ecx |= 1 << 27; // OSXSAVE mirrors the guest's CR4
            }
        }
        r.ebx =
            (r.ebx & 0x0000_FFFF) | ((d.nr_vcpus & 0xFF) << 16) | ((d.active_vcpu & 0xFF) << 24);
        if d.nr_vcpus > 1 {
            r.edx |= 1 << 28; // HTT: advertise logical processor count in EBX[23:16]
        }
    } else if leaf == 0x8000_0008 {
        r.ecx = (r.ecx & !0xFF) | (d.nr_vcpus.saturating_sub(1) & 0xFF);
    }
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

#[cfg(not(test))]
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

#[cfg(not(test))]
fn _rdtsc_wrapper() -> u64 {
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    unsafe { _rdtsc() }
}

#[cfg(not(test))]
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

/// Counts removed from the PIT Channel 2 counter per guest read of port 0x61 / 0x42.
const PIT_STEP: u32 = 256;
/// PIT input clock in Hz.
const PIT_HZ: u64 = 1_193_182;

/// Lightweight PIT Channel 2 + port 0x61 (Port B) model used for guest TSC calibration.
/// Channels 0 and 1 are ignored; only the access modes lobyte, hibyte and lo/hi are modelled.
pub struct PitCh2 {
    /// Port 0x61 bits 0 (gate) and 1 (speaker data).
    port_b: u8,
    /// Access mode from the last Channel 2 command (1 lo, 2 hi, 3 lo/hi).
    access: u8,
    /// Low reload byte waiting for its high byte (lo/hi mode).
    lo: Option<u8>,
    reload: u16,
    armed: bool,
    remaining: u32,
    out: bool,
    refresh: bool,
    /// Latched count for reads of port 0x42 and the next byte to return.
    latch: Option<u16>,
    read_hi: bool,
    /// Channel 0 has been programmed: the legacy tick (IRQ 0) is raised every `ch0_reload` PIT clocks.
    ch0: bool,
    ch0_access: u8,
    ch0_lo: Option<u8>,
    ch0_reload: u32,
    /// Host TSC of the last IRQ 0 (0 = none yet).
    pub ch0_last_tsc: u64,
}

impl PitCh2 {
    pub const fn new() -> Self {
        Self {
            port_b: 0,
            access: 3,
            lo: None,
            reload: 0,
            armed: false,
            remaining: 0,
            out: false,
            refresh: false,
            latch: None,
            read_hi: false,
            ch0: false,
            ch0_access: 3,
            ch0_lo: None,
            ch0_reload: 0x1_0000,
            ch0_last_tsc: 0,
        }
    }

    /// Whether the guest has started the channel 0 system tick.
    pub fn ch0_running(&self) -> bool {
        self.ch0
    }

    /// Host TSC cycles between two channel 0 ticks (`tsc_khz()` scaled by the PIT clock).
    pub fn ch0_period_tsc(&self) -> u64 {
        self.ch0_reload as u64 * tsc_khz() as u64 * 1000 / PIT_HZ
    }

    fn ch0_load(&mut self, v: u16) {
        self.ch0_reload = if v == 0 { 0x1_0000 } else { v as u32 };
        self.ch0 = true;
        self.ch0_last_tsc = 0;
    }

    fn arm(&mut self, reload: u16) {
        self.reload = reload;
        self.remaining = if reload == 0 { 0x1_0000 } else { reload as u32 };
        self.armed = true;
        self.out = false;
    }

    fn tick(&mut self) {
        if self.armed && self.port_b & 1 != 0 && !self.out {
            self.remaining = self.remaining.saturating_sub(PIT_STEP);
            if self.remaining == 0 {
                self.out = true;
            }
        }
    }

    /// Handle one non-string port access on `0x40..=0x43`, `0x61`, `0x70..=0x71` or `0x80`.
    /// Returns the value for `IN`; everything unmodelled reads as 0 and ignores writes.
    pub fn handle_io(&mut self, port: u16, write: bool, val: u32) -> u32 {
        let b = val as u8;
        match (port, write) {
            (0x40, true) => {
                match self.ch0_access {
                    1 => self.ch0_load(b as u16),
                    2 => self.ch0_load((b as u16) << 8),
                    _ => match self.ch0_lo.take() {
                        None => self.ch0_lo = Some(b),
                        Some(lo) => self.ch0_load(lo as u16 | (b as u16) << 8),
                    },
                }
                0
            }
            (0x43, true) => {
                if b >> 6 == 0 && (b >> 4) & 3 != 0 {
                    self.ch0_access = (b >> 4) & 3;
                    self.ch0_lo = None;
                }
                if b >> 6 == 2 {
                    match (b >> 4) & 3 {
                        0 => {
                            self.latch = Some(self.remaining.min(0xFFFF) as u16);
                            self.read_hi = false;
                        }
                        a => {
                            self.access = a;
                            self.lo = None;
                            self.armed = false;
                            self.out = false;
                        }
                    }
                }
                0
            }
            (0x42, true) => {
                match self.access {
                    1 => self.arm(b as u16),
                    2 => self.arm((b as u16) << 8),
                    _ => match self.lo.take() {
                        None => self.lo = Some(b),
                        Some(lo) => self.arm(lo as u16 | (b as u16) << 8),
                    },
                }
                0
            }
            (0x42, false) => {
                let cur = self.latch.unwrap_or(self.remaining.min(0xFFFF) as u16);
                self.tick();
                let v = match self.access {
                    1 => cur as u8,
                    2 => (cur >> 8) as u8,
                    _ => {
                        let v = if self.read_hi {
                            (cur >> 8) as u8
                        } else {
                            cur as u8
                        };
                        self.read_hi = !self.read_hi;
                        if !self.read_hi {
                            self.latch = None;
                        }
                        v
                    }
                };
                v as u32
            }
            (0x61, true) => {
                self.port_b = b & 3;
                0
            }
            (0x61, false) => {
                self.tick();
                self.refresh = !self.refresh;
                (self.port_b | (self.refresh as u8) << 4 | (self.out as u8) << 5) as u32
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpuid_hv_timing_leaf() {
        let r = emulate(0x4000_0010, 0);
        assert_eq!((r.eax, r.ebx, r.ecx, r.edx), (2_500_000, 1_000_000, 0, 0));
        let n = emulate(0x4000_0011, 0);
        assert_eq!((n.eax, n.ebx, n.ecx, n.edx), (0, 0, 0, 0));
    }

    #[test]
    fn xcr0_validation() {
        assert!(xcr0_valid(1, 7) && xcr0_valid(3, 7) && xcr0_valid(7, 7));
        assert!(!xcr0_valid(0, 7)); // x87 must stay set
        assert!(!xcr0_valid(2, 7));
        assert!(!xcr0_valid(5, 7)); // AVX needs SSE
        assert!(!xcr0_valid(7, 3)); // beyond the host mask
        assert!(!xcr0_valid(1 << 32 | 1, 7));
    }

    #[test]
    fn cpuid_hv_base_leaves_unchanged() {
        let r = emulate(0x4000_0000, 0);
        assert_eq!(r.ebx, u32::from_le_bytes(*b"Hvos"));
        assert_eq!(emulate(0x4000_0002, 0).eax, 0);
    }

    fn arm(p: &mut PitCh2, reload: u16) {
        p.handle_io(0x61, true, 0x01);
        p.handle_io(0x43, true, 0xB0);
        p.handle_io(0x42, true, (reload & 0xFF) as u32);
        p.handle_io(0x42, true, (reload >> 8) as u32);
    }

    #[test]
    fn cpuid_pit_ch2_bit5_expires() {
        let mut p = PitCh2::new();
        arm(&mut p, 1024);
        let first = p.handle_io(0x61, false, 0);
        assert_eq!(first & 0x20, 0, "not expired yet");
        assert_eq!(first & 0x03, 0x01, "gate bit reflected");
        let mut reads = 1;
        while p.handle_io(0x61, false, 0) & 0x20 == 0 {
            reads += 1;
            assert!(reads < 100, "never expired");
        }
        assert_eq!(reads + 1, 1024 / PIT_STEP as usize);
    }

    #[test]
    fn cpuid_pit_ch2_gate_low_never_expires() {
        let mut p = PitCh2::new();
        arm(&mut p, 256);
        p.handle_io(0x61, true, 0x00);
        for _ in 0..10 {
            assert_eq!(p.handle_io(0x61, false, 0) & 0x20, 0);
        }
        p.handle_io(0x61, true, 0x03);
        assert_eq!(p.handle_io(0x61, false, 0) & 0x23, 0x23);
    }

    #[test]
    fn cpuid_legacy_ports_benign() {
        let mut p = PitCh2::new();
        for port in [0x80u16, 0x70, 0x71, 0x40, 0x41] {
            assert_eq!(p.handle_io(port, false, 0), 0);
            assert_eq!(p.handle_io(port, true, 0xFF), 0);
        }
    }

    #[test]
    fn cpuid_strips_host_speculation_flags_from_guests() {
        let l7 = emulate(7, 0);
        assert_eq!(l7.eax, 0);
        assert_eq!(l7.edx & hv_abi::spec::GUEST_STRIP_LEAF7_EDX, 0);
        let l7_sub2 = emulate(7, 2);
        assert_eq!(
            (l7_sub2.eax, l7_sub2.ebx, l7_sub2.ecx, l7_sub2.edx),
            (0, 0, 0, 0)
        );

        let ext8 = emulate(0x8000_0008, 0);
        assert_eq!(ext8.ebx & hv_abi::spec::GUEST_STRIP_EXT8_EBX, 0);

        let ext1e = emulate(0x8000_001E, 0);
        assert_eq!((ext1e.eax, ext1e.ebx, ext1e.ecx, ext1e.edx), (0, 0, 0, 0));

        let ext21 = emulate(0x8000_0021, 0);
        assert_eq!(ext21.eax & !hv_abi::spec::GUEST_ALLOW_EXT21_EAX, 0);
        assert_eq!(ext21.eax & hv_abi::spec::EXT21_EAX_AUTO_IBRS, 0);
        assert_eq!((ext21.ebx, ext21.ecx, ext21.edx), (0, 0, 0));
    }
}
