# Progress
| ID  | Title                               | Status | Notes |
|-----|-------------------------------------|--------|-------|
| 0.1 | Workspace skeleton + state files    | done   | bootstrap |
| 0.2 | xtask test-qemu runner + selftest   | done   | gate-0.2 exit 0; verdict/selftest/qemu + main test-qemu |
| 0.3 | xtask iso (Limine, xorriso)         | done   | gate-0.3 exit 0; iso.rs + main iso + boot/limine.conf (Limine v11.x-binary) |
| 0.4 | scripts/gate-all.sh                 | done   | bootstrap |
| 0.5 | scripts/ci.sh                       | done   | bootstrap |
| 1.1 | Kernel+arch crates build bare-metal | done   | gate-1.1 exit 0; entry 0xffffffff80000000; no build-std needed |
| 1.2 | Serial, Limine handshake, panic | done   | gate-1.2 exit 0; serial online, base rev 6, qemu_exit(0x10) |
| 1.3 | Print HHDM + memory map | done   | gate-1.3 exit 0; HHDM 0xffff800000000000, 21 mm entries, 509 MiB usable |
| 1.4 | GDT/TSS/IDT + IST | done | gate-1.4 exit 0; GDT/TSS/IDT loaded, #BP self-test ok, no #DF/panic |
| 1.5 | Fault self-tests (#UD, #DF) | done | gate-1.5 exit 0; #UD handler ok, #DF on IST stack, no panic |
| 1.6 | Frame allocator (mm crate, host tests) | done | gate-1.6 exit 0; 13 integration tests pass, no_std build ok |
| 1.7 | PMM + kernel heap | done | gate-1.7 exit 0; frame alloc + heap ok (sum=499500), 127617 free frames |
| 1.8 | CPU report (Intel+AMD) + ACPI tables | done | gate-1.8 exit 0; vendor/brand/features/svm + RSDP rev=0, 5 tables (FACP/APIC/HPET/MCFG/WAET) |
| 1.9 | Phase 1 marker; BIOS+UEFI boot | done | gate-1.9 exit 0; BIOS (SeaBIOS) + UEFI (OVMF) both PASS, "[hvos] Phase 1 complete" seen |
