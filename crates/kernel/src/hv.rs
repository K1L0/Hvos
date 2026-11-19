//! Phase 2 (SVM) entry point: probe for SVM, enable it, and (in later cards)
//! build the VMCB and run a guest.
//!
//! This module owns the `FrameSource` adapter over the kernel's global frame
//! allocator and the HHDM offset used to map physical frames to kernel
//! virtual addresses.

use core::sync::atomic::{AtomicU64, Ordering};

use arch_x86_64::svm::{self, FrameSource};

/// The HHDM offset, set once by [`phase2`] before any frame is mapped.
static HHDM_OFFSET: AtomicU64 = AtomicU64::new(0);

/// `FrameSource` backed by the kernel's global frame allocator
/// (`crate::memory::FRAMES`) and the HHDM offset.
pub struct KernelFrames;

impl FrameSource for KernelFrames {
    fn alloc_zeroed_frame(&mut self) -> Option<u64> {
        let pa = crate::memory::FRAMES.lock().as_mut()?.alloc()?;
        zero_range(pa, 4096);
        Some(pa)
    }

    fn alloc_zeroed_contiguous(&mut self, frames: u64, align_frames: u64) -> Option<u64> {
        let pa = crate::memory::FRAMES
            .lock()
            .as_mut()?
            .alloc_contiguous(frames, align_frames)?;
        zero_range(pa, frames * 4096);
        Some(pa)
    }

    fn phys_to_virt(&self, pa: u64) -> *mut u8 {
        (HHDM_OFFSET.load(Ordering::Relaxed) + pa) as *mut u8
    }
}

/// Zero `len` bytes at physical address `pa` through the HHDM.
fn zero_range(pa: u64, len: u64) {
    let va = (HHDM_OFFSET.load(Ordering::Relaxed) + pa) as *mut u8;
    unsafe {
        // SAFETY: `va` is the HHDM-mapped address of a physical frame range we
        // just allocated from the global allocator; it is valid for `len`
        // bytes, properly aligned, and not aliased by any other reference.
        // Writing zeros is well-defined.
        core::ptr::write_bytes(va, 0, len as usize);
    }
}

/// Phase 2: probe for SVM and enable it.
///
/// Never panics when SVM is unsupported or disabled by firmware: in that case
/// it prints a skip message and returns.
pub fn phase2(hhdm: u64) {
    HHDM_OFFSET.store(hhdm, Ordering::Relaxed);

    let caps = match svm::probe() {
        Ok(c) => c,
        Err(svm::SvmError::Unsupported) | Err(svm::SvmError::DisabledByFirmware) => {
            arch_x86_64::serial_println!("[svm] unsupported, skipping Phase 2");
            return;
        }
        Err(e) => {
            arch_x86_64::serial_println!("[svm] probe error: {:?}, skipping Phase 2", e);
            return;
        }
    };
    arch_x86_64::serial_println!(
        "[svm] probe: nrips={} npt={} asids={} flush_by_asid={} vmcb_clean={} decode_assists={}",
        caps.nrips,
        caps.npt,
        caps.asids,
        caps.flush_by_asid,
        caps.vmcb_clean,
        caps.decode_assists
    );

    let mut src = KernelFrames;
    let hsave = match svm::enable(&mut src) {
        Ok(r) => r,
        Err(e) => {
            arch_x86_64::serial_println!("[svm] enable failed: {:?}, skipping Phase 2", e);
            return;
        }
    };
    let efer = unsafe {
        // SAFETY: EFER (0xC0000080) is a valid, readable MSR on x86_64.
        arch_x86_64::cpu::rdmsr(svm::MSR_EFER)
    };
    arch_x86_64::serial_println!("[svm] enabled (efer={:#x}, hsave={:#x})", efer, hsave.pa);

    // Build the VMCB (controls + flat 64-bit guest state). No VMRUN yet.
    let mut vcpu = match svm::vmcb::SvmVcpu::new(&mut src, caps) {
        Ok(v) => v,
        Err(e) => {
            arch_x86_64::serial_println!("[svm] vcpu alloc failed: {:?}, skipping VMCB", e);
            return;
        }
    };
    unsafe {
        // SAFETY: we are at CPL 0 with SVM enabled, and the VMCB page is valid.
        vcpu.setup_controls();
        // SAFETY: as above; `vmsave` snapshots the host's segment/sysenter state
        // into the VMCB. `rip`/`rsp` point into the guest's own code/stack.
        vcpu.setup_guest_flat64(
            crate::guest::guest_entry as *const () as u64,
            crate::guest::guest_stack_top() - 8,
        );
    }

    // Read back the VMCB fields and run the VMRUN consistency precheck.
    let v = vcpu.view();
    let efer = v.u64_at(svm_defs::OFF_EFER);
    let cr0 = v.u64_at(svm_defs::OFF_CR0);
    let cr4 = v.u64_at(svm_defs::OFF_CR4);
    let cs_attrib = v.seg(svm_defs::OFF_CS).1;
    let intercept_w4 = v.u32_at(svm_defs::OFF_INTERCEPT_W4);
    let asid = v.u32_at(svm_defs::OFF_ASID);
    match svm_defs::vmrun_precheck(efer, cr0, cr4, cs_attrib, intercept_w4, asid) {
        Ok(()) => {
            use arch_x86_64::svm::exit::Action;
            arch_x86_64::serial_println!("[svm] vmcb ready");
            // Run the guest in a loop, handling each exit.
            loop {
                unsafe {
                    // SAFETY: SVM is enabled, we are at CPL 0, and the VMCB is
                    // valid and consistent (the precheck just passed).
                    vcpu.run();
                }
                match unsafe {
                    // SAFETY: a VMRUN has just returned, so the VMCB holds a
                    // valid exit code; SVM is enabled and we are at CPL 0.
                    vcpu.handle_exit()
                } {
                    Action::Resume => continue,
                    Action::Halt => break,
                    Action::Fatal => panic!("guest died"),
                }
            }
            arch_x86_64::serial_println!("[hvos] guest halted cleanly");
        }
        Err(e) => {
            arch_x86_64::serial_println!("[svm] vmcb precheck failed: {}", e);
            panic!("[svm] vmcb precheck failed: {}", e);
        }
    }
}
