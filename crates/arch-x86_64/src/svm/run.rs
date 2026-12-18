//! The `VMRUN` assembly stub.
//!
//! `svm_vmrun` saves the host's non-`VMRUN`-managed GPRs, loads the guest
//! GPRs from the `GuestRegs` buffer, and executes `VMRUN`. After `#VMEXIT`
//! the CPU restores host RSP/RIP/RAX, so execution continues right after
//! `vmrun` with the stack holding `[regs ptr][host save pa]` and RAX = the
//! guest VMCB PA. The instruction order is fixed; do not reorder it.

use super::vmcb::{GuestRegs, SvmVcpu};

unsafe extern "C" {
    fn svm_vmrun(regs: *mut GuestRegs, guest_vmcb_pa: u64, host_save_pa: u64, ibpb_on_exit: u64);
}
core::arch::global_asm!(
    r#"
    .global svm_vmrun
svm_vmrun:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    push rcx
    push rdx
    push rdi
    mov  rax, rdx
    vmsave rax
    mov  rax, rsi
    mov  rbx, [rdi + 0]
    mov  rcx, [rdi + 8]
    mov  rdx, [rdi + 16]
    mov  rsi, [rdi + 24]
    mov  rbp, [rdi + 40]
    mov  r8,  [rdi + 48]
    mov  r9,  [rdi + 56]
    mov  r10, [rdi + 64]
    mov  r11, [rdi + 72]
    mov  r12, [rdi + 80]
    mov  r13, [rdi + 88]
    mov  r14, [rdi + 96]
    mov  r15, [rdi + 104]
    mov  rdi, [rdi + 32]
    clgi
    vmload rax
    vmrun rax
    vmsave rax
    push rdi
    mov  rdi, [rsp + 8]
    mov  [rdi + 0], rbx
    mov  [rdi + 8], rcx
    mov  [rdi + 16], rdx
    mov  [rdi + 24], rsi
    mov  [rdi + 40], rbp
    mov  [rdi + 48], r8
    mov  [rdi + 56], r9
    mov  [rdi + 64], r10
    mov  [rdi + 72], r11
    mov  [rdi + 80], r12
    mov  [rdi + 88], r13
    mov  [rdi + 96], r14
    mov  [rdi + 104], r15
    pop  rax
    mov  [rdi + 32], rax
    mov  rax, [rsp + 8]
    vmload rax
    mov  rcx, [rsp + 16]
    test rcx, rcx
    jz   2f
    mov  ecx, 0x49
    mov  eax, 1
    xor  edx, edx
    wrmsr
2:
    stgi
    add  rsp, 24
    pop  r15
    pop  r14
    pop  r13
    pop  r12
    pop  rbx
    pop  rbp
    ret
"#
);

impl SvmVcpu {
    /// Run the guest once via `VMRUN` and return the SVM exit code.
    ///
    /// The exit code is read from the VMCB (`OFF_EXIT_CODE`) after the stub
    /// returns. The guest's non-`VMRUN`-managed GPRs round-trip through
    /// `self.regs`; the host's GPRs are preserved across the call.
    ///
    /// # Safety
    ///
    /// The caller must ensure SVM is enabled (`EFER.SVME`), that this VMCB is
    /// valid and consistent (see `setup_controls`/`setup_guest_flat64`), and
    /// that we are at CPL 0 on the CPU that built it. `VMRUN` is a privileged
    /// SVM instruction that faults otherwise.
    pub unsafe fn run(&mut self) -> u64 {
        // SAFETY: forwarded directly to `run_with_ibpb(false)` under the same preconditions.
        unsafe { self.run_with_ibpb(false) }
    }

    /// Run the guest once via `VMRUN` and, when `ibpb` is true, issue
    /// `WRMSR IA32_PRED_CMD (0x49) = 1` (`IBPB`) immediately after `#VMEXIT`
    /// while `GIF=0` and before returning into host Rust code (Batch 48B).
    ///
    /// # Safety
    ///
    /// Same preconditions as [`Self::run`]; additionally, the caller must only
    /// pass `ibpb = true` when host CPUID confirmed `IA32_PRED_CMD` / `IBPB`
    /// support (otherwise `wrmsr 0x49` raises `#GP`).
    pub unsafe fn run_with_ibpb(&mut self, ibpb: bool) -> u64 {
        // SAFETY: we are at CPL 0 with SVM enabled; `self.vmcb.pa` and
        // `self.host_save.pa` are valid, 4 KiB-aligned frames we allocated,
        // `self.regs` is a valid `GuestRegs` buffer, and `ibpb` is gated on
        // host CPUID `IBPB` support by the caller.
        unsafe {
            svm_vmrun(
                &mut self.regs,
                self.vmcb.pa,
                self.host_save.pa,
                u64::from(ibpb),
            );
        }
        svm_defs::normalize_exit_code(self.view().u64_at(svm_defs::OFF_EXIT_CODE))
    }
}
