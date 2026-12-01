# Linux x86-64 `bzImage` Guest Boot & 16550A UART Emulation

## 1. Linux x86-64 Direct `startup_64` Boot Protocol (`crates/linux-boot`)
- `hvos` boots 64-bit Linux `bzImage` kernels directly in 64-bit long mode (`CR0.PG = 1`, `EFER.LMA = 1`, interrupts disabled `IF = 0`), matching the Linux x86-64 64-bit entry contract:
  - `RSI` = `0x0000_7000` (guest physical address of zero-initialized `struct boot_params`, 4096 bytes).
  - `RIP` = `0x0010_0200` (`code32_start + 0x200`, the 64-bit `startup_64` entry point).
  - `RSP` = `0x0000_6FF0` (valid 16-byte aligned bootstrap stack below `boot_params`).
- Guest Physical Memory Layout (`16 MiB` default Linux `domU`):
  - `0x0000_1000`: Bootstrap 64-bit GDT (`0x00` null, `0x08` unused, `0x10` `__KERNEL_CS` 64-bit code, `0x18` `__KERNEL_DS` data).
  - `0x0000_2000..=0x0000_4FFF`: 4-level identity page tables (`PML4` at `0x2000`, `PDPT` at `0x3000`, `PD` with `16 x 2 MiB` huge pages at `0x4000`, mapping `0x0000_0000..0x0200_0000`).
  - `0x0000_7000`: `struct boot_params` (populated setup header, E820 table at `0x2D0`, `cmd_line_ptr = 0x0000_8000`, `ramdisk_image = 0x0080_0000`, `ramdisk_size`).
  - `0x0000_8000`: Null-terminated kernel command line (`console=ttyS0 earlyprintk=serial,0x3f8,115200`).
  - `0x0010_0000`: Protected-mode kernel payload (bytes after `(setup_sects + 1) * 512` of `bzImage`).
  - `0x0080_0000`: Optional `initramfs` (`newc` cpio archive).
- E820 Memory Map (`e820_entries = 3`):
  - Entry 0: `0x0000_0000 .. 0x0009_FC00` (`E820_RAM = 1`)
  - Entry 1: `0x0009_FC00 .. 0x0010_0000` (`E820_RESERVED = 2`, EBDA / BIOS area)
  - Entry 2: `0x0010_0000 .. ram_bytes` (`E820_RAM = 1`)

## 2. Hypercall `Hc::DomLoadLinux = 30` (`crates/hv-abi`)
- `Hc::DomLoadLinux = 30`: `(rdi = req_gpa, rsi = 0) -> 0`
  - Privileged (`dom0`-only) hypercall taking `LinuxLoadReq` (`#[repr(C)]`):
    - `dom_id: u32`, `_pad: u32`
    - `bzimage_gpa: u64`, `bzimage_len: u64`
    - `initrd_gpa: u64`, `initrd_len: u64`
    - `cmdline_gpa: u64`, `cmdline_len: u64`
  - Reads the `bzImage`, optional `initrd`, and `cmdline` from `dom0` guest RAM, validates `bzImage` headers via `linux-boot`, maps `16 MiB` of guest RAM into `dom_id` (replacing default `1 MiB` RAM if needed), populates GDT/page tables/`BootParams`, and sets the VMCB entry state (`RIP = 0x10_0200`, `RSI = 0x7000`, `CR3 = 0x2000`).

## 3. Emulated 16550A UART (`0x3F8..=0x3FF`) & Legacy ISA Stubs
- `crates/kernel/src/uart16550.rs` attaches a per-domain `Uart16550` on COM1 (`0x3F8..=0x3FF`):
  - Supports `DLAB` (`LCR` bit 7) divisor latch reads/writes, `IER`, `FCR`/`IIR`, `LCR`, `MCR`, `LSR` (`0x60` = `THRE | TEMT` always ready, plus `DR = 0x01` when RX bytes are queued), `MSR`, and `SCR`.
  - Characters written to `THR` (`0x3F8` when `DLAB == 0`) are line-buffered and flushed on `\n` (or buffer full / domain halt) as `[linux-ttyS0] (d<id>) <line>`.
- Legacy ISA port stubs in `sched.rs` quietly absorb standard early-boot probes (`0x20..=0x21`, `0xA0..=0xA1` 8259 PIC, `0x40..=0x43` PIT, `0x61` system control port B, `0x80` I/O delay) without triggering `unexpected exit`.

## 4. `dom0>` Command & Gate Expectations (`10.4`)
- `vm-boot-linux`: creates a `domU`, loads the bundled Linux `bzImage` + `initramfs` via `Hc::DomLoadLinux`, runs the domain until completion, prints `[linux-ttyS0] (d2) Linux version 6.12.0-hvos` and `[linux-ttyS0] (d2) initramfs: /etc/motd -> Hello from hvos Linux initramfs!`, destroys the domain, and leaves `mem` free frames unchanged.
