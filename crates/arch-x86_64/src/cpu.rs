//! x86_64 CPU primitives: I/O port access, QEMU control, and CPU/feature reporting.

use core::arch::asm;
use core::arch::x86_64::{__cpuid, __cpuid_count, CpuidResult};

/// Write a byte to an I/O port.
pub unsafe fn outb(port: u16, v: u8) {
    unsafe {
        asm!(
            "out dx, al",
            in("dx") port,
            in("al") v,
            options(nomem, nostack, preserves_flags)
        );
    }
}

/// Read a byte from an I/O port.
pub unsafe fn inb(port: u16) -> u8 {
    let ret: u8;
    unsafe {
        asm!(
            "in al, dx",
            in("dx") port,
            out("al") ret,
            options(nomem, nostack, preserves_flags)
        );
    }
    ret
}

/// Read an MSR.
///
/// # Safety
///
/// The caller must ensure `msr` is a valid, readable MSR index on this CPU
/// (i.e. the corresponding feature bit is set). Reading an invalid MSR
/// raises `#GP`.
pub unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        // SAFETY: `rdmsr` reads the MSR indexed by `ecx` into `eax:edx`. The
        // caller guarantees `msr` is a valid, readable MSR (see the function
        // docs). It clobbers `eax` and `edx` (captured) and has no other
        // side effects.
        asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack)
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

/// Write a 64-bit value to an MSR.
///
/// # Safety
///
/// The caller must ensure `msr` is a valid, writable MSR index on this CPU
/// (i.e. the corresponding feature bit is set). Writing an invalid MSR
/// raises `#GP`.
pub unsafe fn wrmsr(msr: u32, v: u64) {
    unsafe {
        // SAFETY: `wrmsr` writes the value in `eax:edx` to the MSR indexed by
        // `ecx`. The caller guarantees `msr` is a valid, writable MSR (see the
        // function docs). It clobbers no registers other than the inputs and
        // has no other side effects.
        asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") (v & 0xFFFF_FFFF),
            in("edx") (v >> 32),
            options(nomem, nostack)
        );
    }
}

/// Read CR0.
///
/// # Safety
///
/// Reading CR0 is a read-only operation with no side effects; it is safe on
/// any x86_64 CPU. Marked `unsafe` only to match the other control-register
/// accessors.
pub unsafe fn read_cr0() -> u64 {
    let v: u64;
    unsafe {
        // SAFETY: `mov rax, cr0` reads CR0 into RAX. It clobbers no other
        // registers and has no side effects.
        asm!("mov rax, cr0", out("rax") v, options(nomem, nostack));
    }
    v
}

/// Read CR3.
///
/// # Safety
///
/// Reading CR3 is a read-only operation with no side effects.
pub unsafe fn read_cr3() -> u64 {
    let v: u64;
    unsafe {
        // SAFETY: `mov rax, cr3` reads CR3 into RAX. It clobbers no other
        // registers and has no side effects.
        asm!("mov rax, cr3", out("rax") v, options(nomem, nostack));
    }
    v
}

/// Read CR4.
///
/// # Safety
///
/// Reading CR4 is a read-only operation with no side effects.
pub unsafe fn read_cr4() -> u64 {
    let v: u64;
    unsafe {
        // SAFETY: `mov rax, cr4` reads CR4 into RAX. It clobbers no other
        // registers and has no side effects.
        asm!("mov rax, cr4", out("rax") v, options(nomem, nostack));
    }
    v
}

/// Read the CS segment selector.
///
/// # Safety
///
/// Reading a segment selector is a read-only operation with no side effects.
pub unsafe fn read_cs() -> u16 {
    let v: u16;
    unsafe {
        // SAFETY: `mov ax, cs` reads the CS selector into AX. It clobbers no
        // other registers and has no side effects.
        asm!("mov ax, cs", out("ax") v, options(nomem, nostack));
    }
    v
}

/// Read the DS segment selector.
///
/// # Safety
///
/// Reading a segment selector is a read-only operation with no side effects.
pub unsafe fn read_ds() -> u16 {
    let v: u16;
    unsafe {
        // SAFETY: `mov ax, ds` reads the DS selector into AX. It clobbers no
        // other registers and has no side effects.
        asm!("mov ax, ds", out("ax") v, options(nomem, nostack));
    }
    v
}

/// Read the SS segment selector.
///
/// # Safety
///
/// Reading a segment selector is a read-only operation with no side effects.
pub unsafe fn read_ss() -> u16 {
    let v: u16;
    unsafe {
        // SAFETY: `mov ax, ss` reads the SS selector into AX. It clobbers no
        // other registers and has no side effects.
        asm!("mov ax, ss", out("ax") v, options(nomem, nostack));
    }
    v
}

/// Read the ES segment selector.
///
/// # Safety
///
/// Reading a segment selector is a read-only operation with no side effects.
pub unsafe fn read_es() -> u16 {
    let v: u16;
    unsafe {
        // SAFETY: `mov ax, es` reads the ES selector into AX. It clobbers no
        // other registers and has no side effects.
        asm!("mov ax, es", out("ax") v, options(nomem, nostack));
    }
    v
}

/// Execute `cpuid` with the given leaf (eax) and subleaf 0.
fn cpuid(leaf: u32) -> CpuidResult {
    // `__cpuid_count` is a safe intrinsic on this target (x86_64-unknown-none);
    // it is a read-only instruction that clobbers eax/ebx/ecx/edx (captured into
    // the returned `CpuidResult`) and has no other side effects.
    __cpuid_count(leaf, 0)
}

/// Test a bit in a u32.
#[inline]
fn bit(v: u32, n: u32) -> bool {
    v & (1 << n) != 0
}

/// Print the CPU vendor, brand, feature flags, and (if present) SVM/VMX details.
pub fn report() {
    // Vendor: leaf 0, EBX:EDX:ECX order (12 chars).
    // `__cpuid` is a safe intrinsic on this target; it is a read-only instruction
    // that clobbers eax/ebx/ecx/edx (captured into the returned `CpuidResult`).
    let v = __cpuid(0);
    let vendor_bytes = [
        (v.ebx & 0xff) as u8,
        (v.ebx >> 8) as u8,
        (v.ebx >> 16) as u8,
        (v.ebx >> 24) as u8,
        (v.edx & 0xff) as u8,
        (v.edx >> 8) as u8,
        (v.edx >> 16) as u8,
        (v.edx >> 24) as u8,
        (v.ecx & 0xff) as u8,
        (v.ecx >> 8) as u8,
        (v.ecx >> 16) as u8,
        (v.ecx >> 24) as u8,
    ];
    let vendor = core::str::from_utf8(&vendor_bytes).unwrap_or("<invalid>");
    crate::serial_println!("[cpu] vendor: {}", vendor);

    // Max extended leaf.
    let max_ext = cpuid(0x8000_0000).eax;

    // Brand: leaves 0x80000002..=0x80000004 (16 bytes each), trimmed.
    if max_ext >= 0x8000_0004 {
        let mut brand = [0u8; 48];
        for (i, leaf) in (0x8000_0002..=0x8000_0004).enumerate() {
            let r = cpuid(leaf);
            let bytes = [
                (r.eax & 0xff) as u8,
                (r.eax >> 8) as u8,
                (r.eax >> 16) as u8,
                (r.eax >> 24) as u8,
                (r.ebx & 0xff) as u8,
                (r.ebx >> 8) as u8,
                (r.ebx >> 16) as u8,
                (r.ebx >> 24) as u8,
                (r.ecx & 0xff) as u8,
                (r.ecx >> 8) as u8,
                (r.ecx >> 16) as u8,
                (r.ecx >> 24) as u8,
                (r.edx & 0xff) as u8,
                (r.edx >> 8) as u8,
                (r.edx >> 16) as u8,
                (r.edx >> 24) as u8,
            ];
            brand[i * 16..i * 16 + 16].copy_from_slice(&bytes);
        }
        // Trim trailing padding (CPUID pads the brand with NUL and/or spaces).
        let len = brand
            .iter()
            .rposition(|b| *b != b' ' && *b != 0)
            .map(|p| p + 1)
            .unwrap_or(0);
        let brand = core::str::from_utf8(&brand[..len]).unwrap_or("<invalid>");
        crate::serial_println!("[cpu] brand: {}", brand);
    }

    // Features.
    let leaf1 = cpuid(1);
    let vmx = bit(leaf1.ecx, 5);
    let hypervisor = bit(leaf1.ecx, 31);
    let x2apic = bit(leaf1.ecx, 21);
    let pcid = bit(leaf1.ecx, 17);

    let (svm, nx, g1g) = if max_ext >= 0x8000_0001 {
        let ext1 = cpuid(0x8000_0001);
        (bit(ext1.ecx, 2), bit(ext1.edx, 20), bit(ext1.edx, 26))
    } else {
        (false, false, false)
    };

    crate::serial_println!(
        "[cpu] features: vmx={} svm={} hypervisor={} x2apic={} nx={} 1gib={} pcid={}",
        vmx,
        svm,
        hypervisor,
        x2apic,
        nx,
        g1g,
        pcid
    );

    // Max physical address bits.
    if max_ext >= 0x8000_0008 {
        let ext8 = cpuid(0x8000_0008);
        crate::serial_println!("[cpu] maxphyaddr: {}", ext8.eax & 0xff);
    }

    // SVM details.
    if svm {
        let ext_a = cpuid(0x8000_000A);
        let asids = ext_a.ebx;
        let npt = bit(ext_a.edx, 0);
        let vm_cr = unsafe { rdmsr(0xC001_0114) };
        let efer = unsafe { rdmsr(0xC000_0080) };
        crate::serial_println!(
            "[svm] asids={} npt={} vm_cr={:#x} efer={:#x}",
            asids,
            npt,
            vm_cr,
            efer
        );
    }

    // VMX details.
    if vmx {
        let fc = unsafe { rdmsr(0x3A) };
        crate::serial_println!("[vmx] feature_control={:#x}", fc);
    }
}

/// Exit QEMU with the given status code.
///
/// QEMU reports the exit status as `(code << 1) | 1`.
pub fn qemu_exit(code: u8) -> ! {
    unsafe {
        outb(0xf4, code);
    }
    loop {
        unsafe {
            asm!("hlt", options(nomem, nostack));
        }
    }
}

/// Halt the CPU in an infinite loop.
pub fn halt_loop() -> ! {
    loop {
        unsafe {
            asm!("hlt", options(nomem, nostack));
        }
    }
}
