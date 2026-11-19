//! VMCB construction for a single SVM vCPU: control area + flat 64-bit guest
//! state.
//!
//! This module allocates the VMCB page, the run-loop host-save page, the IOPM,
//! and the MSRPM, and fills the control and guest-state fields. It does NOT
//! execute `VMRUN` (that is a later card); it only builds and prechecks the
//! VMCB.

use core::arch::asm;

use svm_defs as defs;

use super::{FrameSource, Region, SvmCaps, SvmError};
use crate::cpu;

/// Guest general-purpose registers that are NOT saved/restored by `VMRUN`.
///
/// `VMRUN` saves/restores RAX, RIP, RSP (and the other state-save fields), but
/// the remaining GPRs (RBX, RCX, RDX, RSI, RDI, RBP, R8-R15) are handled in
/// software. This struct holds them, in a fixed layout.
#[repr(C)]
#[derive(Default)]
pub struct GuestRegs {
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
}

// Layout assertions: 14 x 8 = 112 bytes, and each field at its expected offset.
const _: () = assert!(core::mem::size_of::<GuestRegs>() == 112);
const _: () = assert!(core::mem::offset_of!(GuestRegs, rbx) == 0);
const _: () = assert!(core::mem::offset_of!(GuestRegs, rcx) == 8);
const _: () = assert!(core::mem::offset_of!(GuestRegs, rdx) == 16);
const _: () = assert!(core::mem::offset_of!(GuestRegs, rsi) == 24);
const _: () = assert!(core::mem::offset_of!(GuestRegs, rdi) == 32);
const _: () = assert!(core::mem::offset_of!(GuestRegs, rbp) == 40);
const _: () = assert!(core::mem::offset_of!(GuestRegs, r8) == 48);
const _: () = assert!(core::mem::offset_of!(GuestRegs, r9) == 56);
const _: () = assert!(core::mem::offset_of!(GuestRegs, r10) == 64);
const _: () = assert!(core::mem::offset_of!(GuestRegs, r11) == 72);
const _: () = assert!(core::mem::offset_of!(GuestRegs, r12) == 80);
const _: () = assert!(core::mem::offset_of!(GuestRegs, r13) == 88);
const _: () = assert!(core::mem::offset_of!(GuestRegs, r14) == 96);
const _: () = assert!(core::mem::offset_of!(GuestRegs, r15) == 104);

/// A single SVM vCPU: its VMCB, host-save page, IOPM, MSRPM, and software-
/// saved guest registers.
pub struct SvmVcpu {
    /// The VMCB page (4 KiB).
    pub vmcb: Region,
    /// The host-save page for the run loop's `VMSAVE` (separate from
    /// `VM_HSAVE_PA`).
    pub host_save: Region,
    /// The I/O permission map (12 KiB).
    pub iopm: Region,
    /// The MSR permission map (8 KiB).
    pub msrpm: Region,
    /// Software-saved guest GPRs (RBX, RCX, RDX, RSI, RDI, RBP, R8-R15).
    pub regs: GuestRegs,
    /// The SVM capabilities this vCPU was built with.
    pub caps: SvmCaps,
}

impl SvmVcpu {
    /// Allocate the VMCB, host-save page, IOPM, and MSRPM, and initialize the
    /// IOPM/MSRPM to intercept everything.
    pub fn new(src: &mut impl FrameSource, caps: SvmCaps) -> Result<Self, SvmError> {
        // VMCB: one zeroed 4 KiB frame.
        let vmcb_pa = src.alloc_zeroed_frame().ok_or(SvmError::OutOfMemory)?;
        let vmcb = Region {
            pa: vmcb_pa,
            va: src.phys_to_virt(vmcb_pa),
        };

        // Host-save page: one zeroed 4 KiB frame (separate from VM_HSAVE_PA).
        let host_save_pa = src.alloc_zeroed_frame().ok_or(SvmError::OutOfMemory)?;
        let host_save = Region {
            pa: host_save_pa,
            va: src.phys_to_virt(host_save_pa),
        };

        // IOPM: 3 contiguous zeroed frames (12 KiB).
        let iopm_pa = src
            .alloc_zeroed_contiguous(3, 1)
            .ok_or(SvmError::OutOfMemory)?;
        let iopm = Region {
            pa: iopm_pa,
            va: src.phys_to_virt(iopm_pa),
        };

        // MSRPM: 2 contiguous zeroed frames (8 KiB).
        let msrpm_pa = src
            .alloc_zeroed_contiguous(2, 1)
            .ok_or(SvmError::OutOfMemory)?;
        let msrpm = Region {
            pa: msrpm_pa,
            va: src.phys_to_virt(msrpm_pa),
        };

        // Fill IOPM and MSRPM with 0xFF (intercept every port / MSR).
        unsafe {
            // SAFETY: iopm.va and msrpm.va are valid, aligned pointers to the
            // freshly allocated IOPM (12 KiB) and MSRPM (8 KiB) regions. Writing
            // 0xFF to every byte is well-defined and marks all ports/MSRs as
            // intercepted.
            core::ptr::write_bytes(iopm.va, 0xFF, defs::IOPM_SIZE);
            core::ptr::write_bytes(msrpm.va, 0xFF, defs::MSRPM_SIZE);
        }

        Ok(SvmVcpu {
            vmcb,
            host_save,
            iopm,
            msrpm,
            regs: GuestRegs::default(),
            caps,
        })
    }

    /// A mutable view over the VMCB page for reading/writing its fields.
    pub fn view(&self) -> defs::VmcbView<'_> {
        unsafe {
            // SAFETY: self.vmcb.va is the HHDM-mapped virtual pointer to the
            // VMCB page we allocated in `new` (a zeroed 4 KiB frame). It is
            // valid for 4096 bytes and 4096-aligned. Creating a `&mut [u8]`
            // from the raw pointer is valid because it is a raw pointer (not a
            // borrow of a Rust value) and we are the sole owner of this page.
            let page = core::slice::from_raw_parts_mut(self.vmcb.va, 4096);
            defs::VmcbView::new(page)
        }
    }

    /// Fill the VMCB control area with the intercepts and bases for this batch.
    ///
    /// # Safety
    ///
    /// Writes to the VMCB control area (hardware state). The caller must ensure
    /// the VMCB page is valid and that SVM is enabled.
    pub unsafe fn setup_controls(&mut self) {
        let mut v = self.view();
        // Intercept all 32 exceptions.
        v.set_u32(defs::OFF_INTERCEPT_EXC, 0xFFFF_FFFF);
        // W3: CPUID, HLT, IOIO, MSR, SHUTDOWN (NOT INTR/NMI).
        v.set_u32(
            defs::OFF_INTERCEPT_W3,
            defs::W3_CPUID | defs::W3_HLT | defs::W3_IOIO | defs::W3_MSR | defs::W3_SHUTDOWN,
        );
        // W4: VMRUN, VMMCALL, VMLOAD, VMSAVE, STGI, CLGI, SKINIT, XSETBV.
        v.set_u32(
            defs::OFF_INTERCEPT_W4,
            defs::W4_VMRUN
                | defs::W4_VMMCALL
                | defs::W4_VMLOAD
                | defs::W4_VMSAVE
                | defs::W4_STGI
                | defs::W4_CLGI
                | defs::W4_SKINIT
                | defs::W4_XSETBV,
        );
        // IOPM / MSRPM bases = physical addresses of the regions.
        v.set_u64(defs::OFF_IOPM_BASE, self.iopm.pa);
        v.set_u64(defs::OFF_MSRPM_BASE, self.msrpm.pa);
        // ASID = 1 (non-zero, required by VMRUN consistency).
        v.set_u32(defs::OFF_ASID, 1);
        // TLB_CTL = 1 (flush all TLB entries on VMRUN).
        v.set_u32(defs::OFF_TLB_CTL, 1);
        // NESTED_CTL = 0 (no NPT in this batch).
        v.set_u64(defs::OFF_NESTED_CTL, 0);
        // INT_CTL = virtual interrupt masking.
        v.set_u32(defs::OFF_INT_CTL, defs::INT_CTL_V_INTR_MASKING);
        // CLEAN = 0 (nothing marked clean).
        v.set_u64(defs::OFF_CLEAN, 0);
    }

    /// Fill the VMCB state-save area with a flat 64-bit guest state.
    ///
    /// First snapshots the host's FS/GS/TR/LDTR/KernelGsBase/STAR/LSTAR/CSTAR/
    /// SFMASK/SYSENTER_* into the VMCB via `vmsave`, then sets the segments,
    /// descriptor tables, control registers, and registers.
    ///
    /// # Safety
    ///
    /// Executes `vmsave` (a privileged SVM instruction) and writes to the VMCB
    /// state-save area (hardware state). The caller must ensure the VMCB page is
    /// valid and that we are at CPL 0.
    pub unsafe fn setup_guest_flat64(&mut self, rip: u64, rsp: u64) {
        // FIRST: snapshot the host's FS/GS/TR/LDTR/KernelGsBase/STAR/LSTAR/
        // CSTAR/SFMASK/SYSENTER_* into the guest VMCB.
        unsafe {
            // SAFETY: VMSAVE (0F 01 DB) with RAX = physical address of the guest
            // VMCB. We are at CPL 0 (host kernel). This writes the host's segment
            // bases and sysenter state into the VMCB page we own. It clobbers no
            // registers other than the input RAX.
            asm!(
                "vmsave rax",
                in("rax") self.vmcb.pa,
                options(nostack)
            );
        }

        // CPL = 0 (a single u8 at OFF_CPL). Written via the raw pointer before
        // creating the `VmcbView` so we never alias its `&mut [u8] with a raw
        // pointer write.
        unsafe {
            // SAFETY: OFF_CPL (0x4CB) is within the 4096-byte VMCB page we own;
            // writing one byte (CPL) is well-defined.
            *self.vmcb.va.add(defs::OFF_CPL) = 0;
        }

        // Now create the view and set the remaining fields.
        let mut v = self.view();

        // Segments: ES/SS/DS = host selectors, ATTR_DATA, limit 0xFFFF_FFFF,
        // base 0.
        let es = unsafe {
            // SAFETY: reading a segment selector is a read-only, side-effect-free
            // operation at CPL 0.
            cpu::read_es()
        };
        let ss = unsafe {
            // SAFETY: as above.
            cpu::read_ss()
        };
        let ds = unsafe {
            // SAFETY: as above.
            cpu::read_ds()
        };
        v.set_seg(defs::OFF_ES, es, defs::ATTR_DATA, 0xFFFF_FFFF, 0);
        v.set_seg(defs::OFF_SS, ss, defs::ATTR_DATA, 0xFFFF_FFFF, 0);
        v.set_seg(defs::OFF_DS, ds, defs::ATTR_DATA, 0xFFFF_FFFF, 0);
        // CS = host cs, ATTR_CODE64, limit 0xFFFF_FFFF, base 0.
        let cs = unsafe {
            // SAFETY: as above.
            cpu::read_cs()
        };
        v.set_seg(defs::OFF_CS, cs, defs::ATTR_CODE64, 0xFFFF_FFFF, 0);

        // GDTR / IDTR from sgdt/sidt (limit u16 + base u64 = 10 bytes, LE).
        let mut gdtr_buf: [u8; 10] = [0u8; 10];
        let mut idtr_buf: [u8; 10] = [0u8; 10];
        unsafe {
            // SAFETY: sgdt writes the GDTR (limit u16 + base u64 = 10 bytes) to
            // the memory pointed to by RDI. `gdtr_buf` is a valid 10-byte buffer.
            asm!(
                "sgdt [rdi]",
                in("rdi") gdtr_buf.as_mut_ptr(),
                options(nostack)
            );
            // SAFETY: sidt writes the IDTR (limit u16 + base u64 = 10 bytes) to
            // the memory pointed to by RDI. `idtr_buf` is a valid 10-byte buffer.
            asm!(
                "sidt [rdi]",
                in("rdi") idtr_buf.as_mut_ptr(),
                options(nostack)
            );
        }
        let gdtr_limit = u16::from_le_bytes([gdtr_buf[0], gdtr_buf[1]]);
        let gdtr_base = u64::from_le_bytes([
            gdtr_buf[2],
            gdtr_buf[3],
            gdtr_buf[4],
            gdtr_buf[5],
            gdtr_buf[6],
            gdtr_buf[7],
            gdtr_buf[8],
            gdtr_buf[9],
        ]);
        let idtr_limit = u16::from_le_bytes([idtr_buf[0], idtr_buf[1]]);
        let idtr_base = u64::from_le_bytes([
            idtr_buf[2],
            idtr_buf[3],
            idtr_buf[4],
            idtr_buf[5],
            idtr_buf[6],
            idtr_buf[7],
            idtr_buf[8],
            idtr_buf[9],
        ]);
        v.set_seg(defs::OFF_GDTR, 0, 0, gdtr_limit as u32, gdtr_base);
        v.set_seg(defs::OFF_IDTR, 0, 0, idtr_limit as u32, idtr_base);

        // CR0/CR3/CR4: current host values.
        let cr0 = unsafe {
            // SAFETY: reading CR0 is a read-only, side-effect-free operation.
            cpu::read_cr0()
        };
        let cr3 = unsafe {
            // SAFETY: reading CR3 is a read-only, side-effect-free operation.
            cpu::read_cr3()
        };
        let cr4 = unsafe {
            // SAFETY: reading CR4 is a read-only, side-effect-free operation.
            cpu::read_cr4()
        };
        v.set_u64(defs::OFF_CR0, cr0);
        v.set_u64(defs::OFF_CR3, cr3);
        v.set_u64(defs::OFF_CR4, cr4);

        // EFER: current host EFER (it contains SVME).
        let efer = unsafe {
            // SAFETY: EFER (0xC0000080) is a valid, readable MSR on x86_64.
            cpu::rdmsr(super::MSR_EFER)
        };
        v.set_u64(defs::OFF_EFER, efer);

        // RFLAGS = 2 (IF set).
        v.set_u64(defs::OFF_RFLAGS, 2);
        // DR7 = 0x400.
        v.set_u64(defs::OFF_DR7, 0x400);
        // DR6 = 0xFFFF_0FF0.
        v.set_u64(defs::OFF_DR6, 0xFFFF_0FF0);

        // G_PAT = rdmsr(0x277).
        let g_pat = unsafe {
            // SAFETY: G_PAT (0x277) is a valid, readable MSR on x86_64 (the PAT
            // is always present).
            cpu::rdmsr(0x277)
        };
        v.set_u64(defs::OFF_G_PAT, g_pat);

        // RAX = 0.
        v.set_u64(defs::OFF_RAX, 0);
        // RIP = rip.
        v.set_u64(defs::OFF_RIP, rip);
        // RSP = rsp.
        v.set_u64(defs::OFF_RSP, rsp);
    }
}
