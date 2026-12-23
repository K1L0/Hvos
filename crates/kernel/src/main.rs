#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

#[cfg(not(test))]
mod ahci;
#[cfg(not(test))]
mod boot;
#[cfg(not(test))]
mod clipboard;
mod cpuid;
#[cfg(not(test))]
mod crypt;
#[cfg(not(test))]
mod diode;
#[cfg(not(test))]
mod domain;
#[cfg(not(test))]
mod e1000e;
#[cfg(not(test))]
#[cfg(feature = "selftest-echo")]
mod echo;
#[cfg(not(test))]
mod event;
#[cfg(not(test))]
mod fb;
#[cfg(not(test))]
mod grant;
#[cfg(not(test))]
mod guest;
#[cfg(not(test))]
mod hda;
#[cfg(not(test))]
mod heap;
#[cfg(not(test))]
mod host_audio;
mod host_blk;
#[cfg(not(test))]
mod host_net;
#[cfg(not(test))]
mod hv;
#[cfg(not(test))]
mod hypercall;
#[cfg(not(test))]
mod img_cat;
#[cfg(not(test))]
#[allow(dead_code)]
mod linux_loader;
#[cfg(not(test))]
mod mem3;
#[cfg(not(test))]
mod memory;
#[cfg(not(test))]
mod msr;
#[cfg(not(test))]
mod nvme;
#[cfg(not(test))]
mod panic;
#[cfg(not(test))]
mod payloads;
#[cfg(not(test))]
#[cfg(any(feature = "selftest-cpl", feature = "selftest-domhc"))]
mod payloads5;
#[cfg(not(test))]
#[cfg(any(feature = "selftest-lapic", feature = "selftest-preempt"))]
mod payloads6;
#[cfg(not(test))]
mod pci;
#[cfg(not(test))]
mod pkg;
#[cfg(not(test))]
mod r8125;
#[cfg(not(test))]
mod sched;
#[cfg(not(test))]
mod sec;
#[cfg(not(test))]
#[cfg(feature = "shell")]
mod shell;
#[cfg(not(test))]
mod smp;
#[cfg(not(test))]
mod snapshot;
#[cfg(not(test))]
mod template;
#[cfg(not(test))]
mod trace;
#[cfg(not(test))]
mod uart16550;
#[cfg(not(test))]
mod usb;
#[cfg(not(test))]
mod virtio;
#[cfg(not(test))]
mod virtio_snd;
#[cfg(not(test))]
#[allow(dead_code)]
mod virtqueue;
#[cfg(not(test))]
mod xhci;

#[cfg(not(test))]
#[cfg(not(feature = "shell"))]
use arch_x86_64::cpu::qemu_exit;
#[cfg(not(test))]
use limine::memmap;

#[cfg(not(test))]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    arch_x86_64::serial::init();
    if arch_x86_64::serial::is_present() {
        arch_x86_64::serial_println!("[hvos] serial online");
    } else {
        // Headless/no-COM1 motherboard fallback: paint an early boot status bar on the
        // Limine framebuffer so bare-metal AMD Ryzen hosts without a legacy 16550 UART
        // show immediate visual boot feedback and never spin on port 0x3FD.
        fb::with_host_fb(|host| {
            if let Some(fb) = host {
                let st = virtio_modern::gpu2d::BarState {
                    left: None,
                    right: None,
                    focused: u32::MAX,
                };
                virtio_modern::gpu2d::render_status_bar(fb, &st);
            }
        });
    }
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

    // Load the GDT/TSS/IDT. The breakpoint self-test (`int3`) is opt-in via
    // the `selftest-bp` feature; it is off by default so that later gates
    // (which forbid any `[exc] #` line) see a clean boot.
    arch_x86_64::gdt::init();
    arch_x86_64::idt::init();
    arch_x86_64::serial_println!("[hvos] GDT/TSS/IDT loaded");
    #[cfg(feature = "selftest-bp")]
    {
        unsafe {
            // SAFETY: `int3` is a breakpoint instruction. It raises `#BP`,
            // which is handled by the breakpoint handler installed above (it
            // prints and returns). It has no other side effects and clobbers
            // no registers.
            core::arch::asm!("int3", options(nomem, nostack));
        }
        arch_x86_64::serial_println!("[hvos] IDT breakpoint ok");
    }

    // Physical memory manager + kernel heap.
    let (heap_virt, heap_size) = memory::init(hhdm.offset, mm.entries());
    unsafe {
        // SAFETY: `heap_virt` is the HHDM-mapped address of the physical heap
        // region reserved by `memory::init`; that region is not used for
        // anything else, and this is the first (and only) allocator init.
        heap::init(heap_virt as usize, heap_size as usize);
    }

    // Frame test: alloc 3 frames, check them, free them, verify the free count
    // is restored.
    let heap_phys = heap_virt - hhdm.offset;
    let free_before = memory::FRAMES
        .lock()
        .as_ref()
        .expect("FRAMES not initialized")
        .free_frames();
    let mut frames = [0u64; 3];
    for i in 0..3 {
        let f = memory::FRAMES
            .lock()
            .as_mut()
            .expect("FRAMES not initialized")
            .alloc()
            .expect("no free frames");
        assert!(f % 4096 == 0, "frame {f:#x} not 4096-aligned");
        assert!(f >= 0x10_0000, "frame {f:#x} below 0x10_0000");
        assert!(
            f + 4096 <= heap_phys || f >= heap_phys + heap_size,
            "frame {f:#x} inside the heap range"
        );
        frames[i] = f;
    }
    assert!(
        frames[0] != frames[1] && frames[1] != frames[2] && frames[0] != frames[2],
        "allocated frames are not distinct"
    );
    for &f in &frames {
        memory::FRAMES
            .lock()
            .as_mut()
            .expect("FRAMES not initialized")
            .free(f)
            .expect("free failed");
    }
    let free_after = memory::FRAMES
        .lock()
        .as_ref()
        .expect("FRAMES not initialized")
        .free_frames();
    assert_eq!(
        free_before, free_after,
        "free_frames changed after alloc/free"
    );
    arch_x86_64::serial_println!("[mm] frame alloc ok (free frames = {})", free_after);

    // Heap test: build a Vec, check the sum, and round-trip a Box.
    let mut v = alloc::vec::Vec::new();
    for i in 0..1000u64 {
        v.push(i);
    }
    let sum: u64 = v.iter().sum();
    assert_eq!(sum, 499500, "Vec sum mismatch");
    let b = alloc::boxed::Box::new(0xdead_beef_u64);
    assert_eq!(*b, 0xdead_beef, "Box round trip failed");
    arch_x86_64::serial_println!("[mm] heap ok (sum={})", sum);

    // CPU feature report (Intel + AMD) and ACPI table listing.
    arch_x86_64::cpu::report();
    fb::init(hhdm.offset);
    let boot_cmd = boot::cmdline();
    let boot_flags = boot::boot_flags();
    let hypervisor = arch_x86_64::cpu::is_hypervisor();
    if !boot_cmd.is_empty() {
        arch_x86_64::serial_println!(
            "[hvos] cmdline=\"{}\" hypervisor={} no_nvme={} safe_ro={}",
            boot_cmd,
            hypervisor,
            u8::from(boot_flags.no_nvme),
            u8::from(boot_flags.force_safe_ro || !hypervisor),
        );
    }
    fb::early_log_args(format_args!(
        "[hvos] hypervisor={} serial={} no_nvme={} safe_ro={}",
        hypervisor,
        arch_x86_64::serial::is_present(),
        u8::from(boot_flags.no_nvme),
        u8::from(boot_flags.force_safe_ro || !hypervisor),
    ));
    let rsdp_opt = boot::RSDP.response().map(|r| r.address as u64);
    match rsdp_opt {
        Some(rsdp_addr) => {
            unsafe {
                // SAFETY: `rsdp_addr` is the RSDP address from Limine (physical
                // or HHDM-virtual); `hhdm.offset` is the HHDM offset. The
                // memory is mapped and readable through the HHDM.
                arch_x86_64::acpi::list_tables(rsdp_addr, hhdm.offset);
            }
        }
        None => {
            arch_x86_64::serial_println!("[acpi] no rsdp");
        }
    }
    // SAFETY: `rsdp_opt` (or BIOS EBDA fallback) and ACPI tables are readable through HHDM.
    let acpi_hw = unsafe { arch_x86_64::acpi::discover_hw(rsdp_opt, hhdm.offset) };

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

    arch_x86_64::serial_println!("[hvos] Phase 1 complete");
    #[cfg(feature = "selftest-echo")]
    echo::run();

    // Phase 2 (SVM): probe and enable. Never panics when SVM is unsupported
    // or disabled by firmware (prints a skip message and returns).
    cpuid::host_init(hhdm.offset, acpi_hw.hpet_phys);
    arch_x86_64::lapic::calibrate_fast_count(hhdm.offset, cpuid::tsc_khz());
    sec::init_bsp();
    pci::host_init(hhdm.offset, acpi_hw);
    smp::init(
        hhdm.offset,
        if acpi_hw.rsdp_phys != 0 {
            Some(acpi_hw.rsdp_phys)
        } else {
            rsdp_opt
        },
    );
    hv::phase2(hhdm.offset);
    host_net::init(hhdm.offset);
    host_blk::init(hhdm.offset);
    img_cat::init(hhdm.offset);
    if !hypervisor || boot_flags.force_safe_ro {
        if ahci::persist_slots_allowed() {
            arch_x86_64::serial_println!(
                "[hvos] safe-mode persistent disk slots enabled (formatted AHCI detected)"
            );
            fb::early_log_args(format_args!(
                "[hvos] persist slots enabled via formatted AHCI"
            ));
        }
    }
    host_audio::init(hhdm.offset);
    xhci::init(hhdm.offset);
    if boot_flags.panic_test {
        panic!("HVOS_PANIC_FB_SMOKE_TEST: intentional bare-metal GOP panic check");
    }
    hv::phase3(hhdm.offset);
    #[cfg(feature = "dom0")]
    hv::boot_dom0(hhdm.offset);
    #[cfg(feature = "selftest-cpl")]
    hv::selftest_cpl(hhdm.offset);
    #[cfg(feature = "selftest-domhc")]
    hv::selftest_domhc(hhdm.offset);
    #[cfg(feature = "selftest-lapic")]
    payloads6::selftest_lapic(hhdm.offset);
    #[cfg(feature = "selftest-preempt")]
    payloads6::selftest_preempt(hhdm.offset);
    #[cfg(feature = "shell")]
    shell::run();

    // Card 44.2: orderly shutdown reached here (dom0 `poweroff`/`quit` issued `Hc::Shutdown`).
    // Perform an ACPI `S5` soft-off (SLP_TYPa | SLP_EN to PM1a_CNT `0x604`/`0xB004`) with an ISA
    // `isa-debug-exit` fallback, so bare-metal UEFI machines power off cleanly.
    #[cfg(feature = "dom0")]
    arch_x86_64::cpu::acpi_s5_poweroff();

    #[cfg(not(feature = "shell"))]
    qemu_exit(0x10);
}
