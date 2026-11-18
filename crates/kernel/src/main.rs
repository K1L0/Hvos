#![no_std]
#![no_main]

mod boot;
mod panic;

use arch_x86_64::cpu::qemu_exit;
use limine::memmap;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    arch_x86_64::serial::init();
    arch_x86_64::serial_println!("[hvos] serial online");
    assert!(
        boot::BASE_REVISION.is_supported(),
        "Limine base revision not supported"
    );

    // HHDM offset (16 hex digits).
    let hhdm = match boot::HHDM.response() {
        Some(r) => r,
        None => panic!("HHDM response missing from Limine"),
    };
    arch_x86_64::serial_print!("[hvos] HHDM offset = 0x{:016x}\n", hhdm.offset);

    // Memory map: one line per entry, plus a usable total.
    let mm = match boot::MEMMAP.response() {
        Some(r) => r,
        None => panic!("memory map response missing from Limine"),
    };
    let mut usable_bytes: u64 = 0;
    for entry in mm.entries() {
        let end = entry.base + entry.length;
        let ty = match entry.type_ {
            memmap::MEMMAP_USABLE => "USABLE",
            memmap::MEMMAP_RESERVED => "RESERVED",
            memmap::MEMMAP_ACPI_RECLAIMABLE => "ACPI_RECLAIMABLE",
            memmap::MEMMAP_ACPI_NVS => "ACPI_NVS",
            memmap::MEMMAP_BAD_MEMORY => "BAD_MEMORY",
            memmap::MEMMAP_BOOTLOADER_RECLAIMABLE => "BOOTLOADER_RECLAIMABLE",
            memmap::MEMMAP_EXECUTABLE_AND_MODULES => "EXECUTABLE_AND_MODULES",
            memmap::MEMMAP_FRAMEBUFFER => "FRAMEBUFFER",
            _ => "UNKNOWN",
        };
        if entry.type_ == memmap::MEMMAP_USABLE {
            usable_bytes += entry.length;
        }
        arch_x86_64::serial_print!("[mm] 0x{:x}..0x{:x} {}\n", entry.base, end, ty);
    }
    let usable_mib = usable_bytes / (1024 * 1024);
    arch_x86_64::serial_print!("[mm] usable total = {} MiB\n", usable_mib);

    // Load the GDT/TSS/IDT, then exercise the breakpoint handler as a
    // self-test: `int3` raises `#BP`, the handler prints and returns.
    arch_x86_64::gdt::init();
    arch_x86_64::idt::init();
    arch_x86_64::serial_println!("[hvos] GDT/TSS/IDT loaded");
    unsafe {
        // SAFETY: `int3` is a breakpoint instruction. It raises `#BP`, which
        // is handled by the breakpoint handler installed above (it prints and
        // returns). It has no other side effects and clobbers no registers.
        core::arch::asm!("int3", options(nomem, nostack));
    }
    arch_x86_64::serial_println!("[hvos] IDT breakpoint ok");

    // Fault self-tests (only active under their respective features; the
    // default build skips both and behaves exactly as before).
    #[cfg(feature = "selftest-ud")]
    unsafe {
        // SAFETY: `ud2` is an undefined-opcode instruction. It raises `#UD`,
        // which is handled by the invalid_opcode handler (it prints and exits
        // QEMU). It has no other side effects and clobbers no registers.
        core::arch::asm!("ud2", options(nomem, nostack));
    }
    #[cfg(feature = "selftest-df")]
    unsafe {
        // SAFETY: reading the canonical-but-unmapped address
        // 0xffff_9000_0000_0000 raises a page fault. With no #PF handler
        // installed (selftest-df), the CPU raises a contributory exception
        // while delivering it, escalating to a double fault (#DF) on the IST
        // stack. The read never completes; the #DF handler exits QEMU.
        let _ = core::ptr::read_volatile(0xffff_9000_0000_0000u64 as *const u8);
    }

    qemu_exit(0x10);
}
