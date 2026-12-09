//! SVM (AMD Secure Virtual Machine) probe and enable.
//!
//! This module detects SVM support, reports its capabilities, and enables it
//! by setting `EFER.SVME` and programming `VM_HSAVE_PA`. It is hardware-facing
//! (CPUID + MSRs); the VMCB byte layout and decoders live in the `svm-defs`
//! crate.

pub mod exit;
pub mod run;
pub mod vmcb;

use core::arch::x86_64::__cpuid_count;

use crate::cpu;

/// EFER MSR index.
pub const MSR_EFER: u32 = 0xC000_0080;
/// EFER bit 12: SVM enable.
pub const EFER_SVME: u64 = 1 << 12;
/// VM_CR MSR index (bit 4 = SVMDIS, firmware-disabled SVM).
pub const MSR_VM_CR: u32 = 0xC001_0114;
/// VM_HSAVE_PA MSR index: physical address of the host save area.
pub const MSR_VM_HSAVE_PA: u32 = 0xC001_0117;

/// A source of physical frames, abstracting the kernel's frame allocator so
/// the arch crate stays decoupled from the kernel's memory layout.
pub trait FrameSource {
    /// Allocate one zeroed 4 KiB frame; return its physical address.
    fn alloc_zeroed_frame(&mut self) -> Option<u64>;
    /// Allocate `frames` contiguous zeroed 4 KiB frames (aligned to
    /// `align_frames` frames); return the physical address of the first.
    fn alloc_zeroed_contiguous(&mut self, frames: u64, align_frames: u64) -> Option<u64>;
    /// Map a physical address to a kernel virtual (HHDM) pointer.
    fn phys_to_virt(&self, pa: u64) -> *mut u8;
}

/// A physical region with its HHDM-mapped virtual pointer.
#[derive(Clone, Copy)]
pub struct Region {
    /// Physical address.
    pub pa: u64,
    /// HHDM-mapped virtual pointer.
    pub va: *mut u8,
}

/// SVM capability bits (from CPUID 0x8000000A).
#[derive(Debug, Clone, Copy)]
pub struct SvmCaps {
    /// Nested page tables (NPT).
    pub npt: bool,
    /// Nested RIP save (valid `nRIP` on exit).
    pub nrips: bool,
    /// Number of address-space IDs.
    pub asids: u32,
    /// Flush-by-ASID support.
    pub flush_by_asid: bool,
    /// VMCB clean bits support.
    pub vmcb_clean: bool,
    /// Decode assists support.
    pub decode_assists: bool,
}

/// Errors from SVM probe/enable.
#[derive(Debug)]
pub enum SvmError {
    /// CPU does not advertise SVM.
    Unsupported,
    /// Firmware disabled SVM (VM_CR.SVMDIS set).
    DisabledByFirmware,
    /// SVM is already enabled (EFER.SVME set).
    AlreadyEnabled,
    /// No free frame for the host save area.
    OutOfMemory,
}

/// Probe for SVM support and report its capabilities.
///
/// Returns `Err(SvmError::Unsupported)` if the CPU lacks SVM, or
/// `Err(SvmError::DisabledByFirmware)` if firmware disabled it.
pub fn probe() -> Result<SvmCaps, SvmError> {
    // Max extended CPUID leaf must reach 0x8000000A.
    let max_ext = __cpuid_count(0x8000_0000, 0).eax;
    if max_ext < 0x8000_000A {
        return Err(SvmError::Unsupported);
    }
    // CPUID 0x80000001 ECX bit 2 = SVM.
    let ext1 = __cpuid_count(0x8000_0001, 0);
    if ext1.ecx & (1 << 2) == 0 {
        return Err(SvmError::Unsupported);
    }
    // VM_CR bit 4 (SVMDIS) set means firmware disabled SVM.
    let vm_cr = unsafe {
        // SAFETY: VM_CR (0xC0010114) is a valid, readable MSR on any CPU that
        // advertises SVM (which we just confirmed). Reading it clobbers no
        // registers and has no side effects.
        cpu::rdmsr(MSR_VM_CR)
    };
    if vm_cr & (1 << 4) != 0 {
        return Err(SvmError::DisabledByFirmware);
    }
    // CPUID 0x8000000A: EBX = ASID count; EDX bits per docs/SVM.md.
    let ext_a = __cpuid_count(0x8000_000A, 0);
    Ok(SvmCaps {
        npt: ext_a.edx & (1 << 0) != 0,
        nrips: ext_a.edx & (1 << 3) != 0,
        asids: ext_a.ebx,
        flush_by_asid: ext_a.edx & (1 << 6) != 0,
        vmcb_clean: ext_a.edx & (1 << 5) != 0,
        decode_assists: ext_a.edx & (1 << 7) != 0,
    })
}

/// Enable SVM on the calling CPU using an already-allocated, zeroed 4 KiB `hsave_pa` frame.
pub fn enable_with_hsave(hsave_pa: u64) -> Result<(), SvmError> {
    let efer = unsafe {
        // SAFETY: EFER (0xC0000080) is a valid, readable MSR on x86_64.
        cpu::rdmsr(MSR_EFER)
    };
    if efer & EFER_SVME != 0 {
        return Err(SvmError::AlreadyEnabled);
    }
    unsafe {
        // SAFETY: VM_HSAVE_PA (0xC0010117) is a valid, writable MSR on a CPU
        // that advertises SVM (the caller probes before enabling). The value
        // is the physical address of a zeroed 4 KiB page owned by this CPU.
        cpu::wrmsr(MSR_VM_HSAVE_PA, hsave_pa);
        // SAFETY: EFER (0xC0000080) is a valid, writable MSR. Setting the
        // SVME bit is the documented way to enable SVM.
        cpu::wrmsr(MSR_EFER, efer | EFER_SVME);
    }
    Ok(())
}

/// Enable SVM: program `VM_HSAVE_PA` with a zeroed frame, then set
/// `EFER.SVME`. Returns the host-save region.
///
/// The caller must keep the returned host-save region alive for the lifetime
/// of SVM use (it is the page the CPU saves/restores host state to on
/// `VMRUN`/`#VMEXIT`).
pub fn enable(src: &mut impl FrameSource) -> Result<Region, SvmError> {
    let efer = unsafe {
        // SAFETY: EFER (0xC0000080) is a valid, readable MSR on x86_64.
        cpu::rdmsr(MSR_EFER)
    };
    if efer & EFER_SVME != 0 {
        return Err(SvmError::AlreadyEnabled);
    }
    let hsave_pa = src.alloc_zeroed_frame().ok_or(SvmError::OutOfMemory)?;
    enable_with_hsave(hsave_pa)?;
    Ok(Region {
        pa: hsave_pa,
        va: src.phys_to_virt(hsave_pa),
    })
}

/// Disable SVM by clearing `EFER.SVME`.
pub fn disable() {
    let efer = unsafe {
        // SAFETY: EFER (0xC0000080) is a valid, readable MSR on x86_64.
        cpu::rdmsr(MSR_EFER)
    };
    unsafe {
        // SAFETY: EFER (0xC0000080) is a valid, writable MSR. Clearing the
        // SVME bit is the documented way to disable SVM.
        cpu::wrmsr(MSR_EFER, efer & !EFER_SVME);
    }
}
