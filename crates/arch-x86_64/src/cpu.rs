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

/// Write a 16-bit word to an I/O port.
pub unsafe fn outw(port: u16, v: u16) {
    unsafe {
        asm!(
            "out dx, ax",
            in("dx") port,
            in("ax") v,
            options(nomem, nostack, preserves_flags)
        );
    }
}

/// Write a 32-bit dword to an I/O port.
pub unsafe fn outl(port: u16, v: u32) {
    unsafe {
        asm!(
            "out dx, eax",
            in("dx") port,
            in("eax") v,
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

/// CPU brand string (CPUID 0x80000002..=0x80000004), trimmed of trailing
/// padding, written into `buf`. `None` when the CPU lacks the leaves.
pub fn brand(buf: &mut [u8; 48]) -> Option<&str> {
    if cpuid(0x8000_0000).eax < 0x8000_0004 {
        return None;
    }
    for (i, leaf) in (0x8000_0002..=0x8000_0004).enumerate() {
        let r = cpuid(leaf);
        for (j, w) in [r.eax, r.ebx, r.ecx, r.edx].into_iter().enumerate() {
            buf[i * 16 + j * 4..i * 16 + j * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
    }
    // Trim trailing padding (CPUID pads the brand with NUL and/or spaces).
    let len = buf
        .iter()
        .rposition(|b| *b != b' ' && *b != 0)
        .map(|p| p + 1)
        .unwrap_or(0);
    Some(core::str::from_utf8(&buf[..len]).unwrap_or("<invalid>"))
}

/// True when `CPUID 0x1 ECX[31]` advertises a hypervisor (QEMU/KVM/etc.); `false` on bare metal.
pub fn is_hypervisor() -> bool {
    bit(cpuid(1).ecx, 31)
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
    let mut brand_buf = [0u8; 48];
    if let Some(brand) = brand(&mut brand_buf) {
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

/// ACPI `S5` (soft-off) sleep type write, plus ISA debug-exit fallback (card 44.2).
///
/// Writes `SLP_TYPa | SLP_EN` to the PIIX4/Q35 `PM1a_CNT` port `0x604` and the Bochs/older QEMU
/// `0xB004` port, then falls back to the `isa-debug-exit` port `0xF4` (QEMU reports status
/// `(code << 1) | 1`). Never returns: on real hardware S5 halts the machine; on QEMU with
/// `-no-reboot` `0xF4` terminates the VM. If neither takes effect the CPU halts.
pub fn acpi_s5_poweroff() -> ! {
    // SLP_TYPa = 0 for S5 on PIIX4/Q35; SLP_EN = bit 13 (0x2000).
    const SLP_EN: u16 = 1 << 13;
    // SAFETY: port writes to the ACPI PM1a_CNT control ports and the debug-exit port have no
    // memory effects and are only performed at CPL 0 during an orderly shutdown.
    unsafe {
        outw(0x604, SLP_EN);
        outw(0xB004, SLP_EN);
        outw(0x4004, SLP_EN);
        outb(0xF4, 0x20);
    }
    loop {
        // SAFETY: halting the CPU has no memory effects.
        unsafe { asm!("hlt", options(nomem, nostack)) }
    }
}

/// Exit QEMU with the given status code.
///
/// QEMU reports the exit status as `(code << 1) | 1`.
pub fn qemu_exit(code: u8) -> ! {
    // SAFETY: writing to QEMU's `isa-debug-exit` port 0xF4 exits QEMU; on bare metal it is a
    // no-op and `cli; hlt` freezes the CPU cleanly so the GOP panic banner remains readable.
    unsafe {
        outb(0xf4, code);
        asm!("cli", options(nomem, nostack));
    }
    loop {
        // SAFETY: halting the CPU at CPL 0 has no memory side effects.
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

/// CR4.OSXSAVE.
const CR4_OSXSAVE: u64 = 1 << 18;
/// PIT input clock in Hz.
const PIT_HZ: u64 = 1_193_182;

/// Read the time-stamp counter.
pub fn rdtsc() -> u64 {
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Measure the TSC frequency in kHz against an HPET MMIO counter (~100 ms window).
/// Returns `None` if `hpet_phys == 0`, the HPET period is invalid, the counter does not advance,
/// or the resulting frequency falls outside `[500_000 ..= 10_000_000]` kHz.
///
/// # Safety
///
/// `hhdm + hpet_phys` must be mapped uncached and point to a valid HPET MMIO register block.
pub unsafe fn calibrate_tsc_hpet(hhdm: u64, hpet_phys: u64) -> Option<u32> {
    if hpet_phys == 0 {
        return None;
    }
    let base = (hhdm + hpet_phys) as usize;
    // SAFETY: caller guarantees `base` is a mapped HPET MMIO block.
    let cap = unsafe { core::ptr::read_volatile(base as *const u64) };
    let period_fs = cap >> 32; // femtoseconds per HPET tick
    if !(100_000..=100_000_000).contains(&period_fs) {
        return None;
    }
    // Enable HPET main counter (General Configuration Register @ +0x10, bit 0).
    let cfg_ptr = (base + 0x10) as *mut u64;
    // SAFETY: standard HPET configuration register.
    let cfg = unsafe { core::ptr::read_volatile(cfg_ptr) };
    if cfg & 1 == 0 {
        // SAFETY: enabling HPET main counter (without touching legacy IRQ routing bit 1).
        unsafe { core::ptr::write_volatile(cfg_ptr, cfg | 1) };
    }
    let cnt_ptr = (base + 0xF0) as *const u64;
    // Target ~100 ms = 10^14 femtoseconds. A longer window makes the MMIO exit latency
    // (tens of microseconds per HPET read under KVM) negligible (<0.05% frequency error).
    let target_ticks = 100_000_000_000_000u64 / period_fs;
    if target_ticks == 0 {
        return None;
    }
    // SAFETY: reading HPET Main Counter Register (+0xF0) and RDTSC.
    let c0 = unsafe { core::ptr::read_volatile(cnt_ptr) };
    let t0 = rdtsc();
    let mut c1 = c0;
    let mut done = false;
    for _ in 0..500_000_000u32 {
        // SAFETY: polling HPET Main Counter Register.
        c1 = unsafe { core::ptr::read_volatile(cnt_ptr) };
        if c1.wrapping_sub(c0) >= target_ticks {
            done = true;
            break;
        }
        core::hint::spin_loop();
    }
    let t1 = rdtsc();
    if !done {
        return None;
    }
    let dt_ticks = c1.wrapping_sub(c0) as u128;
    let dt_tsc = t1.wrapping_sub(t0) as u128;
    let dt_fs = dt_ticks.saturating_mul(period_fs as u128);
    if dt_fs == 0 {
        return None;
    }
    // tsc_khz = (dt_tsc / (dt_fs / 10^15)) / 1000 = dt_tsc * 10^12 / dt_fs
    let khz = (dt_tsc.saturating_mul(1_000_000_000_000u128) / dt_fs) as u64;
    if (500_000..=10_000_000).contains(&khz) {
        Some(khz as u32)
    } else {
        None
    }
}

/// Measure the TSC frequency in kHz against PIT channel 2 (~50 ms gate).
/// `None` when the gate never closes or the result is implausible.
///
/// # Safety
///
/// Performs port I/O on the PIT and port 0x61; must run at CPL 0 before any guest uses them.
pub unsafe fn calibrate_tsc_pit() -> Option<u32> {
    const COUNT: u64 = 59_659; // ~50 ms at 1.193182 MHz
    // SAFETY: standard PIT channel 2 mode-0 programming; the caller owns these ports.
    let (t0, t1, done) = unsafe {
        let b = inb(0x61);
        outb(0x61, b & !0x03); // gate low, speaker off
        outb(0x43, 0xB0); // ch2, lo/hi, mode 0, binary
        outb(0x42, (COUNT & 0xFF) as u8);
        outb(0x42, (COUNT >> 8) as u8);
        outb(0x61, (b & !0x02) | 0x01); // gate high: counting starts
        let t0 = rdtsc();
        let mut spins = 0u32;
        let mut done = false;
        while spins < 50_000_000 {
            if inb(0x61) & 0x20 != 0 {
                done = true;
                break;
            }
            spins += 1;
        }
        let t1 = rdtsc();
        outb(0x61, b & !0x03);
        (t0, t1, done)
    };
    if !done {
        return None;
    }
    let khz = (t1.wrapping_sub(t0)) * PIT_HZ / COUNT / 1000;
    if (500_000..=10_000_000).contains(&khz) {
        Some(khz as u32)
    } else {
        None
    }
}

/// TSC frequency in kHz from CPUID leaf 0x15 (crystal ratio) or 0x16 (base MHz), if reported.
pub fn tsc_khz_from_cpuid() -> Option<u32> {
    // SAFETY: CPUID is available on every x86-64 CPU and has no side effects.
    let max = unsafe { __cpuid(0) }.eax;
    let mut khz = 0u64;
    if max >= 0x15 {
        // SAFETY: as above.
        let r = unsafe { __cpuid(0x15) };
        if r.eax != 0 && r.ebx != 0 && r.ecx != 0 {
            khz = r.ecx as u64 * r.ebx as u64 / r.eax as u64 / 1000;
        }
    }
    if khz == 0 && max >= 0x16 {
        // SAFETY: as above.
        khz = (unsafe { __cpuid(0x16) }.eax & 0xFFFF) as u64 * 1000;
    }
    if (500_000..=10_000_000).contains(&khz) {
        Some(khz as u32)
    } else {
        None
    }
}

/// Write XCR0.
///
/// # Safety
///
/// CR4.OSXSAVE must be set and `v` must be a legal XCR0 value (else `#GP`).
pub unsafe fn xsetbv(v: u64) {
    // SAFETY: caller contract; ECX=0 selects XCR0.
    unsafe {
        asm!("xsetbv", in("ecx") 0u32, in("eax") v as u32, in("edx") (v >> 32) as u32,
            options(nomem, nostack, preserves_flags));
    }
}

/// Enable CR4.OSXSAVE and program XCR0 = `mask`.
///
/// # Safety
///
/// The CPU must support XSAVE and `mask` must be legal and host-supported.
pub unsafe fn enable_xsave(mask: u64) {
    // SAFETY: caller contract; only sets CR4 bit 18 then writes XCR0.
    unsafe {
        let cr4 = read_cr4() | CR4_OSXSAVE;
        asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack));
        xsetbv(mask);
    }
}

/// `xsave` the extended state selected by `mask` into `area`.
///
/// # Safety
///
/// `area` must be 64-byte aligned, large enough for `mask`, and XCR0 must include `mask`.
pub unsafe fn xsave(area: *mut u8, mask: u64) {
    // SAFETY: caller contract.
    unsafe {
        asm!("xsave [{}]", in(reg) area, in("eax") mask as u32, in("edx") (mask >> 32) as u32,
            options(nostack, preserves_flags));
    }
}

/// `xrstor` the extended state selected by `mask` from `area`.
///
/// # Safety
///
/// As [`xsave`]; the area must hold a valid XSAVE image.
pub unsafe fn xrstor(area: *const u8, mask: u64) {
    // SAFETY: caller contract.
    unsafe {
        asm!("xrstor [{}]", in(reg) area, in("eax") mask as u32, in("edx") (mask >> 32) as u32,
            options(nostack, preserves_flags));
    }
}

/// `fxsave` into a 16-byte aligned 512-byte area.
///
/// # Safety
///
/// `area` must be 16-byte aligned and 512 bytes long.
pub unsafe fn fxsave(area: *mut u8) {
    // SAFETY: caller contract.
    unsafe { asm!("fxsave [{}]", in(reg) area, options(nostack, preserves_flags)) };
}

/// `fxrstor` from a 16-byte aligned 512-byte area holding a valid image.
///
/// # Safety
///
/// As [`fxsave`].
pub unsafe fn fxrstor(area: *const u8) {
    // SAFETY: caller contract.
    unsafe { asm!("fxrstor [{}]", in(reg) area, options(nostack, preserves_flags)) };
}
