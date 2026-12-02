# Linux x86-64 `bzImage` Guest Boot & 16550A UART Emulation
(Audited against crates/linux-boot/src/lib.rs, crates/kernel/src/{linux_loader,uart16550,sched,hypercall}.rs, crates/dom0-rt/src/shell.rs.)

## 1. Linux x86-64 Direct `startup_64` Boot Protocol (`crates/linux-boot`)
- `hvos` enters a 64-bit `bzImage` directly in long mode (paging on, `IF = 0`), following the Linux 64-bit boot protocol. `linux_loader::load_linux_guest` sets only:
  - `RIP` = `code32_start + 0x200` (`code32_start` from header offset `0x214`; `0x0010_0000` if it is 0, giving `0x0010_0200`).
  - `RSI` = `0x0000_7000` (GPA of `struct boot_params`, 4096 bytes), `RSP` = `0x0000_6FF0`, `RFLAGS` = 2, `CR3` = `0x0000_2000`.
  - `GDTR` base `0x1000`, limit `0x1F`. `CS` = `0x10` (64-bit code), `DS`/`ES`/`SS` = `0x18` (data), flat, limit `0xFFFF_FFFF`.
  - All other state (`CR0`/`CR4`/`EFER`, NPT, ASID) is the normal domain default from docs/NPT.md.
- Guest physical layout (fixed constants in `linux-boot`; RAM = `LINUX_GUEST_RAM_BYTES` = 16 MiB):
  - `0x0000_1000`: GDT, 32 bytes: `0x00` null, `0x08` null, `0x10` `__KERNEL_CS` (`0x00AF_9A00_0000_FFFF`), `0x18` `__KERNEL_DS` (`0x00CF_9200_0000_FFFF`).
  - `0x0000_2000` PML4, `0x0000_3000` PDPT, `0x0000_4000` PD: 16 x 2 MiB leaf entries (`P|RW|PS` = `0x83`), identity-mapping `0..0x0200_0000` (32 MiB; RAM itself is 16 MiB).
  - `0x0000_6FF0`: initial stack top. `0x0000_7000`: `struct boot_params`. `0x0000_8000`: NUL-terminated command line.
  - `0x0010_0000`: protected-mode payload (bzImage bytes after `(setup_sects + 1) * 512`; `setup_sects == 0` means 4).
  - `0x0080_0000`: initramfs (`newc` cpio), if any.
- `boot_params`: setup header bytes `0x1F1..0x268` copied from the image; then `type_of_loader = 0xFF`, `loadflags |= 1` (LOADED_HIGH), `cmd_line_ptr = 0x8000`, `ramdisk_image = 0x0080_0000` and `ramdisk_size = initrd length` (both 0 without an initrd). `BootParams` is 4096 bytes.
- `parse_bzimage` rejects: image < `0x268` bytes, boot flag (`0x1FE`) != `0xAA55`, magic (`0x202`) != `"HdrS"`, protocol (`0x206`) < `0x0206`, no payload after the setup sectors.
- E820 (`e820_entries = 3`, table in `boot_params`): `0..0x9FC00` RAM (1); `0x9FC00..0x10_0000` reserved (2); `0x10_0000..ram_bytes` RAM (1).

## 2. Hypercall `Hc::DomLoadLinux = 30` (`crates/hv-abi`)
- `(rdi = GPA of LinuxLoadReq in the caller's RAM, rsi = 0) -> 0`. Dom0-only (`needs_privilege`; others get `Perm`).
- `LinuxLoadReq` (`#[repr(C)]`, 56 bytes): `dom_id 0:u32`, `_pad 4:u32`, `bzimage_gpa 8:u64`, `bzimage_len 16:u64`, `initrd_gpa 24:u64`, `initrd_len 32:u64`, `cmdline_gpa 40:u64`, `cmdline_len 48:u64`.
- Limits (`hypercall.rs`): `bzimage_len` 1..=8 MiB, `initrd_len` <= 4 MiB, `cmdline_len` <= 1024, else `Inval`. The loader also needs the kernel to end before `0x80_0000` and the initrd to end within 16 MiB (`Inval`).
- Behavior: copies the three buffers out of the caller's RAM (`Fault` if unmapped), looks up `dom_id` (`NoEnt`), requires it Ready and not Running (`Busy`). The loader validates the image, then grows the target's RAM with one extra extent from its current size (default 1 MiB) up to 16 MiB (`NoMem` on failure; frames are tracked and freed by `DomDestroy`), writes GDT, page tables, `boot_params`, command line + NUL, kernel and initrd, and sets the entry state from section 1. Bad images give `Inval`.
- On success the target gets `built = true` and state Paused, so `DomUnpause` runs it (same as `DomBuild`).

## 3. Emulated 16550A UART (`0x3F8..=0x3FF`) & Legacy ISA Stubs
- `crates/kernel/src/uart16550.rs`: one `Uart16550` per domain on COM1. Access goes through the `EXIT_IOIO` path in `sched.rs`; string/REP forms are `unexpected exit` (Fatal). 8/16-bit `IN` preserves the upper RAX bits.
- Registers: `0x3F8` THR (write) / RBR (read), or `DLL` when `LCR.DLAB` (`LCR` bit 7) is set; `0x3F9` `IER` or `DLM` (DLAB); `0x3FA` write `FCR`, read `IIR` = `0x01` (no interrupt pending); `0x3FB` `LCR`; `0x3FC` `MCR`; `0x3FD` `LSR` = `0x60` (`THRE | TEMT`) `| 0x01` (`DR`) when the RX FIFO is non-empty (writes ignored); `0x3FE` `MSR` = `0xB0` (writes ignored); `0x3FF` `SCR`.
- IIR always reads `0x01`; there is no loopback. RX bytes come from `Hc::DomConsoleInput` (section 5); RBR pops the oldest queued byte and reads 0 when empty.
- THR bytes are line-buffered (256-byte buffer): `\r` is dropped, `\n` flushes, and a flush is forced at 255 buffered bytes. Each line prints as `[linux-ttyS0] (d<id>) <line>`. A partial line is flushed when the guest halts with `IF = 0` (`HLT` = finished).
- Legacy ISA stubs (`sched.rs`): ports `0x20..=0x21`, `0xA0..=0xA1` (8259 PIC), `0x40..=0x43` (PIT), `0x61`, `0x80`. Reads return 0, writes are ignored, no `unexpected exit`.

## 4. `dom0>` Command & Gate Expectations (`10.4`)
- The guest "kernel" built by `xtask/src/iso.rs` into `target/linux-guest/{bzImage,initramfs.cpio}` is a synthetic bzImage: hand-assembled `startup_64` code that prints a banner on COM1, walks the cpio for `etc/motd`, prints it, then `cli; hlt`. It is not a real Linux kernel. Command line: `console=ttyS0 earlyprintk=serial,0x3f8,115200`.
- `vm-boot-linux` (no arguments): `DomCreate` (256 pages, name `linux`), `DomLoadLinux`, `DomUnpause` (runs until halt), `DomDestroy`, then prints `linux guest exited cleanly`. Guest output seen on the console: `[linux-ttyS0] (d2) Linux version 6.12.0-hvos` and `[linux-ttyS0] (d2) initramfs: /etc/motd -> Hello from hvos Linux initramfs!`. `mem` free frames are unchanged afterwards.

## 5. Batch 11: vLAPIC MMIO (`0xFEE0_0000`), Guest MSRs & COM1 RX
Register and MSR tables: docs/ABI.md (Batch 11) and docs/VLAPIC_MSR.md.
- vLAPIC: GPA `0xFEE0_0000..=0xFEE0_0FFF` is outside guest RAM; accesses take an #NPF that `sched.rs` decodes (32-bit `mov` load/store/store-imm only) and routes to the domain's `Vlapic` (`crates/vlapic`). The guest enables it with SVR bit 8, then programs the LVT timer (vector, periodic bit 17, mask bit 16) and ICR. Ticks come from host timer INTR exits and guest `HLT`; the vector is delivered as a pending vIRQ. EOI (`0x0B0`) clears the highest ISR bit.
- Guest MSRs: `VMEXIT_MSR` goes through `msr::handle_msr` and the per-domain `GuestMsrs` (APIC_BASE, MTRRCAP, MISC_ENABLE, PAT, MTRR_DEF_TYPE, STAR/LSTAR/CSTAR/SFMASK, FS/GS/KERNEL_GS base, TSC_AUX). Unknown MSRs read 0 and ignore writes. TSC and EFER writes inject #GP(0).
- COM1 RX: dom0 calls `Hc::DomConsoleInput(dom_id, byte)`; bytes go into a 32-byte FIFO (`LSR.DR`, read via RBR). With IER bit 0 set the domain also gets vIRQ `0x24`.
- Bundled guests: `bzImage` (10.4 banner + motd) and `bzImage-sh` (11.4 interactive: vLAPIC timer, MSR reads, COM1 shell; cmdline adds `hvos.shell=1`). `vm-linux-sh` feeds `uname`, `ticks`, `poweroff` and checks the replies.

## 6. Using your own `bzImage` + initramfs
- `dom0-rt` (built with `--features shell`) embeds `target/linux-guest/bzImage`, `bzImage-sh` and `initramfs.cpio` via `include_bytes!`, so those files are what `vm-boot-linux` / `vm-linux-sh` load.
- Caveat: `cargo xtask iso --dom0-shell` (and `cargo xtask dom0-shell`) regenerates all three files first (`write_linux_guest` in `xtask/src/iso.rs`), overwriting anything you dropped there. To use your own files, copy them over after that step and rebuild dom0-rt and the ISO without re-running it; xtask has no option for this yet.
- Size limits: the artifacts live inside dom0's 2 MiB RAM (ELF at `0x1_0000`, stack top `0x18_0000`), so about 1.5 MiB in total; the hypercall itself allows bzImage <= 8 MiB and initrd <= 4 MiB (guest RAM 16 MiB, initrd at `0x80_0000`, kernel must end below it). A stock distro kernel is far larger.
- Booting a real Linux kernel has not been tested. It would need a boot protocol >= 2.06 image, `console=ttyS0`, a BusyBox `newc` cpio initramfs, and would only see the emulated devices above (16550A, vLAPIC, legacy ISA stubs, virtio-console/blk, the section 5 MSR set; no IOAPIC or working PIT/HPET).
