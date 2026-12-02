//! `VMEXIT_CPUID` and safe `VMEXIT_MSR` handling for guest domains.

#[cfg(not(test))]
use core::arch::x86_64::_rdtsc;
use core::arch::x86_64::{__cpuid, __cpuid_count, CpuidResult};

#[cfg(not(test))]
use crate::domain::Domain;
#[cfg(not(test))]
use crate::hypercall::Outcome;

/// Guest-visible TSC frequency in kHz (leaf `0x4000_0010`, EAX).
pub const TSC_KHZ: u32 = 2_500_000;
/// Guest-visible APIC bus frequency in kHz (leaf `0x4000_0010`, EBX).
pub const APIC_BUS_KHZ: u32 = 1_000_000;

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
            r.ecx &= !(1 << 24); // no TSC-deadline: guests use the MMIO LAPIC timer
            // No XSAVE: XCR0 is not context-switched by VMRUN, so guests stay on FXSAVE.
            r.ecx &= !((1 << 26) | (1 << 27) | (1 << 28) | (1 << 29) | (1 << 12)); // XSAVE OSXSAVE AVX F16C FMA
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
            eax: TSC_KHZ,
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
            r.ecx &= !(1 << 2); // no SVM: guests must not attempt nested VMRUN
            r
        }
        7 => {
            // SAFETY: as above (CPUID is always available on SVM-capable CPUs).
            let mut r = unsafe { __cpuid_count(7, subleaf) };
            if subleaf == 0 {
                r.ebx &= !(1 << 9); // ERMS
                r.edx &= !(1 << 4); // FSRM
            }
            r
        }
        _ => {
            // SAFETY: as above.
            unsafe { __cpuid_count(leaf, subleaf) }
        }
    }
}

#[cfg(not(test))]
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

    /// Host TSC cycles between two channel 0 ticks (`TSC_KHZ` scaled by the PIT clock).
    pub fn ch0_period_tsc(&self) -> u64 {
        self.ch0_reload as u64 * TSC_KHZ as u64 * 1000 / PIT_HZ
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
}
