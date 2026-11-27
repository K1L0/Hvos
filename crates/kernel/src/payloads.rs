//! Guest test payloads. Provided by the project owner: do NOT edit, rewrite or reformat.
//! Every payload is position independent and is copied to guest-physical 0x1000.
//! Guests run in 64-bit mode with an identity-mapped guest page table (VA == GPA).

use core::arch::global_asm;

global_asm!(
    r#"
    .section .rodata.payloads, "a"
    .balign 16
    .global payload_npf_start
    .global payload_npf_end
payload_npf_start:
    mov eax, 0x10000000
    mov rbx, [rax]
    hlt
payload_npf_end:

    .balign 16
    .global payload_io_start
    .global payload_io_end
payload_io_start:
    mov dx, 0xE9
    mov al, 0x48
    out dx, al
    mov al, 0x69
    out dx, al
    mov dx, 0x1234
    in al, dx
    movzx edi, al
    mov eax, 0x7f00
    vmmcall
    mov ecx, 0x1B
    rdmsr
    mov edi, eax
    mov eax, 0x7f00
    vmmcall
    mov ecx, 0x1B
    mov eax, 0xFEE00800
    xor edx, edx
    wrmsr
    hlt
payload_io_end:

    .balign 16
    .global payload_hello_start
    .global payload_hello_end
payload_hello_start:
    mov r12d, 3
.Lhello_loop:
    lea rdi, [rip + .Lhello_msg]
    mov esi, 13
    mov eax, 1
    vmmcall
    inc byte ptr [rip + .Lhello_digit]
    mov eax, 3
    vmmcall
    dec r12d
    jnz .Lhello_loop
    hlt
.Lhello_msg:
    .ascii "hello tick "
.Lhello_digit:
    .ascii "0"
    .ascii "\n"
payload_hello_end:
"#
);

unsafe extern "C" {
    static payload_npf_start: u8;
    static payload_npf_end: u8;
    static payload_io_start: u8;
    static payload_io_end: u8;
    static payload_hello_start: u8;
    static payload_hello_end: u8;
}

fn blob(start: *const u8, end: *const u8) -> &'static [u8] {
    let len = end as usize - start as usize;
    // SAFETY: start and end delimit one contiguous, immutable blob emitted by the global_asm above.
    unsafe { core::slice::from_raw_parts(start, len) }
}

/// Reads GPA 0x10000000 (unmapped in the NPT) then halts: expect a nested page fault.
pub fn npf() -> &'static [u8] {
    // SAFETY: only the addresses of the extern statics are taken.
    unsafe { blob(&raw const payload_npf_start, &raw const payload_npf_end) }
}

/// OUT 0xE9 'H','i'; IN from 0x1234; hypercall 0x7f00 (report edi); RDMSR 0x1B; report; WRMSR 0x1B; HLT.
pub fn io() -> &'static [u8] {
    // SAFETY: only the addresses of the extern statics are taken.
    unsafe { blob(&raw const payload_io_start, &raw const payload_io_end) }
}

/// Three times: ConsoleWrite("hello tick N\n"), SchedYield; then HLT.
pub fn hello() -> &'static [u8] {
    // SAFETY: only the addresses of the extern statics are taken.
    unsafe { blob(&raw const payload_hello_start, &raw const payload_hello_end) }
}
