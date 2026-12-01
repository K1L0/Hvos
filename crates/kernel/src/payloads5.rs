//! Batch 5 guest payloads (card 5.1). Position independent, copied to GPA 0x1000.

use core::arch::global_asm;

// Loads a GDT with DPL=3 code/data descriptors, `iretq`s into CPL 3 and executes
// VMMCALL there. The hypervisor must inject #GP(0); the guest has no IDT, so it dies.
global_asm!(
    r#"
    .section .rodata.payloads5, "a"
    .balign 16
    .global payload_cpl3_start
    .global payload_cpl3_end
payload_cpl3_start:
    lea rax, [rip + .Lcpl3_gdt]
    mov [rip + .Lcpl3_gdtr + 2], rax
    lgdt [rip + .Lcpl3_gdtr]
    lea rax, [rip + .Lcpl3_user]
    push 0x1B
    push 0xE0000
    push 2
    push 0x23
    push rax
    iretq
.Lcpl3_user:
    xor eax, eax
    vmmcall
.Lcpl3_spin:
    jmp .Lcpl3_spin
    .balign 16
.Lcpl3_gdt:
    .quad 0
    .quad 0x00AF9B000000FFFF
    .quad 0x00CF93000000FFFF
    .quad 0x00CFF3000000FFFF
    .quad 0x00AFFB000000FFFF
.Lcpl3_gdtr:
    .word 5 * 8 - 1
    .quad 0
payload_cpl3_end:
"#
);

unsafe extern "C" {
    static payload_cpl3_start: u8;
    static payload_cpl3_end: u8;
    #[cfg(feature = "selftest-domhc")]
    static payload_domhc_start: u8;
    #[cfg(feature = "selftest-domhc")]
    static payload_domhc_end: u8;
}

/// Enters CPL 3 via `iretq` and executes VMMCALL there.
#[cfg(feature = "selftest-cpl")]
pub fn cpl3_vmmcall() -> &'static [u8] {
    // SAFETY: start and end delimit one contiguous, immutable blob emitted by the global_asm above;
    // only the addresses of the extern statics are taken.
    unsafe {
        let start = &raw const payload_cpl3_start;
        let len = &raw const payload_cpl3_end as usize - start as usize;
        core::slice::from_raw_parts(start, len)
    }
}

// Card 5.2: a privileged parent that creates, builds, runs and destroys two children
// (an unprivileged one that probes DomCreate, and a "hello" one), then compares
// SysInfo.pool_free_pages before and after. Frame (rbp): +0x000 SysInfo, +0x080 DomCreate,
// +0x0C0 DomBuild, +0x100 saved free pages.
global_asm!(
    r#"
    .section .rodata.payloads5, "a"
    .balign 16
    .global payload_domhc_start
    .global payload_domhc_end
payload_domhc_start:
    sub rsp, 0x200
    mov rbp, rsp
    mov rdi, rbp
    mov eax, 4
    vmmcall
    test rax, rax
    jnz .Ldomhc_fail
    mov rax, [rbp + 24]
    mov [rbp + 0x100], rax
    lea r12, [rip + .Ldomhc_unpriv]
    lea r13, [rip + .Ldomhc_unpriv_end]
    sub r13, r12
    call .Ldomhc_run_child
    test rax, rax
    jnz .Ldomhc_fail
    lea r12, [rip + .Ldomhc_child]
    lea r13, [rip + .Ldomhc_child_end]
    sub r13, r12
    call .Ldomhc_run_child
    test rax, rax
    jnz .Ldomhc_fail
    mov rdi, rbp
    mov eax, 4
    vmmcall
    test rax, rax
    jnz .Ldomhc_fail
    mov rax, [rbp + 24]
    cmp rax, [rbp + 0x100]
    jne .Ldomhc_leak
    lea rdi, [rip + .Ldomhc_msg_bal]
    mov esi, 24
    mov eax, 1
    vmmcall
    mov eax, 31
    vmmcall
    jmp .Ldomhc_halt
.Ldomhc_leak:
    lea rdi, [rip + .Ldomhc_msg_leak]
    mov esi, 22
    mov eax, 1
    vmmcall
    jmp .Ldomhc_halt
.Ldomhc_fail:
    lea rdi, [rip + .Ldomhc_msg_fail]
    mov esi, 25
    mov eax, 1
    vmmcall
.Ldomhc_halt:
    hlt
    jmp .Ldomhc_halt

# r12 = image GPA, r13 = image length. Returns 0 in rax or a negative errno.
.Ldomhc_run_child:
    lea rdi, [rbp + 0x80]
    xor eax, eax
    mov ecx, 5
    rep stosq
    mov dword ptr [rbp + 0x80], 1
    mov qword ptr [rbp + 0x88], 256
    mov dword ptr [rbp + 0x90], 1
    lea rdi, [rbp + 0x80]
    mov eax, 16
    vmmcall
    test rax, rax
    js .Ldomhc_ret
    mov r14, rax
    mov [rbp + 0xC0], r14d
    mov dword ptr [rbp + 0xC4], 1
    mov [rbp + 0xC8], r12
    mov [rbp + 0xD0], r13
    mov qword ptr [rbp + 0xD8], 0x1000
    lea rdi, [rbp + 0xC0]
    mov eax, 17
    vmmcall
    test rax, rax
    jnz .Ldomhc_ret
    mov rdi, r14
    mov eax, 18
    vmmcall
    test rax, rax
    jnz .Ldomhc_ret
    mov rdi, r14
    mov eax, 20
    vmmcall
.Ldomhc_ret:
    ret

# Unprivileged child: DomCreate must fail with -EPERM (-1).
.Ldomhc_unpriv:
    xor edi, edi
    mov eax, 16
    vmmcall
    cmp rax, -1
    jne 2f
    lea rdi, [rip + .Ldomhc_msg_deny]
    mov esi, 22
    jmp 3f
2:
    lea rdi, [rip + .Ldomhc_msg_nodeny]
    mov esi, 26
3:
    mov eax, 1
    vmmcall
    hlt
.Ldomhc_msg_deny:
    .ascii "[domhc] unpriv denied\n"
.Ldomhc_msg_nodeny:
    .ascii "[domhc] unpriv NOT denied\n"
.Ldomhc_unpriv_end:

.Ldomhc_child:
    lea rdi, [rip + .Ldomhc_msg_ran]
    mov esi, 18
    mov eax, 1
    vmmcall
    hlt
.Ldomhc_msg_ran:
    .ascii "[domhc] child ran\n"
.Ldomhc_child_end:

.Ldomhc_msg_bal:
    .ascii "[domhc] frames balanced\n"
.Ldomhc_msg_leak:
    .ascii "[domhc] frames LEAKED\n"
.Ldomhc_msg_fail:
    .ascii "[domhc] hypercall failed\n"
payload_domhc_end:
"#
);

/// Privileged parent for the domain-control selftest (card 5.2).
#[cfg(feature = "selftest-domhc")]
pub fn domhc_parent() -> &'static [u8] {
    // SAFETY: start and end delimit one contiguous, immutable blob emitted by the global_asm above;
    // only the addresses of the extern statics are taken.
    unsafe {
        let start = &raw const payload_domhc_start;
        let len = &raw const payload_domhc_end as usize - start as usize;
        core::slice::from_raw_parts(start, len)
    }
}
