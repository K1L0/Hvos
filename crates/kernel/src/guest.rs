//! Guest entry point and guest stack for the SVM guest.
//!
//! The guest is a flat 64-bit program that shares the host's page tables, GDT,
//! and IDT. Its entry point identifies the hypervisor via `CPUID` and issues a
//! `VMMCALL` (or halts). This card only builds the VMCB pointing at
//! `guest_entry`; the actual `VMRUN` happens in a later card.

/// A 16 KiB guest stack, aligned to 16 bytes (the x86-64 ABI requirement).
#[repr(align(16))]
struct GuestStack([u8; 16 * 1024]);

static GUEST_STACK: GuestStack = GuestStack([0u8; 16 * 1024]);

/// Return the top (highest address) of the guest stack, as a `u64`.
pub fn guest_stack_top() -> u64 {
    (GUEST_STACK.0.as_ptr() as u64) + (GUEST_STACK.0.len() as u64)
}

/// The guest's entry point.
///
/// Identifies the hypervisor: `CPUID` with leaf `0x40000000` returns the
/// hypervisor's vendor string in `EBX:EDX:ECX`. If it is `"HVOS"`
/// (`0x534F5648` in EBX), issue a valid `VMMCALL` (eax=1); otherwise issue an
/// invalid one (eax=0xBAD). Either way, fall through to `HLT`.
#[unsafe(naked)]
pub extern "C" fn guest_entry() -> ! {
    core::arch::naked_asm!(
        "mov eax, 0x40000000",
        "cpuid",
        "cmp ebx, 0x534F5648",
        "jne 3f",
        "mov eax, 1",
        "vmmcall",
        "jmp 4f",
        "3:",
        "mov eax, 0xBAD",
        "vmmcall",
        "4:",
        "hlt",
        "jmp 4b"
    );
}

/// A guest payload whose first instruction is `ud2` (undefined opcode).
///
/// `ud2` raises `#UD` (vector 6) immediately on entry. Used by the
/// `selftest-svm-ud` negative test, which expects the VMCB's exception
/// intercept to turn that `#UD` into a `#VMEXIT` the hypervisor reports as
/// `Fatal`.
#[unsafe(naked)]
pub extern "C" fn guest_entry_ud2() -> ! {
    core::arch::naked_asm!("ud2");
}
