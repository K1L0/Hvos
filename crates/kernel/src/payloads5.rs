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
}

/// Enters CPL 3 via `iretq` and executes VMMCALL there.
pub fn cpl3_vmmcall() -> &'static [u8] {
    // SAFETY: start and end delimit one contiguous, immutable blob emitted by the global_asm above;
    // only the addresses of the extern statics are taken.
    unsafe {
        let start = &raw const payload_cpl3_start;
        let len = &raw const payload_cpl3_end as usize - start as usize;
        core::slice::from_raw_parts(start, len)
    }
}
