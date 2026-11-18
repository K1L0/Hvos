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
