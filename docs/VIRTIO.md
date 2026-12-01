# Virtual PCI Bus (`0xCF8`/`0xCFC`) & Paravirtualized VirtIO Devices

## 1. Virtual PCI Configuration Space (`0xCF8` / `0xCFC`)
- Each `Domain` owns a `PciBus` (`crates/kernel/src/pci.rs`) exposing Bus 0 devices via standard Type 0 PCI Mechanism #1 I/O ports:
  - `0x0CF8` (`CONFIG_ADDRESS`, 32-bit R/W): bit 31 = Enable, bits `23:16` = Bus, bits `15:11` = Device (`0..31`), bits `10:8` = Function (`0..7`), bits `7:2` = Register DWORD offset.
  - `0x0CFC..=0x0CFF` (`CONFIG_DATA`, 8/16/32-bit R/W): accesses the selected PCI configuration register (or returns all-`1`s `0xFF`/`0xFFFF`/`0xFFFF_FFFF` when disabled, `bus != 0`, `func != 0`, or unpopulated slot).
- Standard Virtual Devices on Bus 0:
  - `00:00.0`: Host Bridge (`vendor = 0x1AF4` or `0x8086`, `device = 0x1237`, class `0x060000`).
  - `00:01.0`: `virtio-console` (`vendor = 0x1AF4`, `device = 0x1003`, `subsys_vendor = 0x1AF4`, `subsys_id = 0x0003`, class `0x078000`, `BAR0 = 0xC001` [I/O ports `0xC000..=0xC03F`], `Interrupt Line = 0x41`).
  - `00:02.0`: `virtio-blk` (`vendor = 0x1AF4`, `device = 0x1001`, `subsys_vendor = 0x1AF4`, `subsys_id = 0x0002`, class `0x018000`, `BAR0 = 0xC041` [I/O ports `0xC040..=0xC07F`], `Interrupt Line = 0x42`).
- BAR sizing protocol: writing `0xFFFF_FFFF` to `BAR0` (`0x10`) masks writable address bits so guest probes read back `0xFFFF_FFC1` (64-byte I/O BAR).

## 2. Legacy VirtIO I/O Register Map (`BAR0 + offset`)
- `0x00` (`DEVICE_FEATURES`, 32-bit R): supported feature bits.
- `0x04` (`GUEST_FEATURES`, 32-bit R/W): acknowledged guest features.
- `0x08` (`QUEUE_PFN`, 32-bit R/W): guest physical page frame number (`gpa >> 12`) of the split virtqueue.
- `0x0C` (`QUEUE_SIZE`, 16-bit R): ring entry count (`64`).
- `0x0E` (`QUEUE_SELECT`, 16-bit R/W): active queue index (`0` = RX/blk, `1` = TX).
- `0x10` (`QUEUE_NOTIFY`, 16-bit W): kicks queue `val` for immediate processing.
- `0x12` (`DEVICE_STATUS`, 8-bit R/W): `0` resets device; `ACKNOWLEDGE (1) | DRIVER (2) | DRIVER_OK (4)`.
- `0x13` (`ISR_STATUS`, 8-bit R): clears interrupt pending bit on read (`bit 0 = queue interrupt`).
- `0x14+`: Device-specific config (`virtio-blk` capacity in 512-byte sectors at `0x14..=0x1B`, default `128` sectors = `64 KiB`).

## 3. Split Virtqueue Layout (`crates/virtio-defs` & `crates/kernel/src/virtqueue.rs`)
- Given `QUEUE_PFN` (`base_gpa = pfn << 12`) and `QUEUE_SIZE = N` (`64`):
  - Descriptor Table at `base_gpa`: `N * 16` bytes (`VirtqDesc`: `addr: u64`, `len: u32`, `flags: u16`, `next: u16`).
  - Available Ring at `base_gpa + N * 16`: `flags: u16`, `idx: u16`, `ring: [u16; N]`.
  - Used Ring aligned to `4096` bytes (`align_up(avail_end, 4096)`): `flags: u16`, `idx: u16`, `ring: [VirtqUsedElem; N]` (`id: u32`, `len: u32`).
- Every descriptor GPA and length is bounds-checked against the domain's mapped guest RAM (`0..ram_bytes`), with chain length capped at `N` to prevent malicious descriptor loops.

## 4. `dom0>` Commands & Gate Expectations (`9.4`)
- `pci-ls`: inspects virtual Bus 0 devices and prints `00:01.0 1af4:1003 virtio-console bar0=0xc000 irq=0x41` and `00:02.0 1af4:1001 virtio-blk bar0=0xc040 irq=0x42`.
- `virtio-test`: creates a `domU` with the `virtio-test` payload, runs its PCI scan, `virtio-blk` sector write/read verification, and `virtio-console` TX message, destroys the domain, and prints `virtio-blk ok: sector0=hvos-virtio-blk` and `virtio-console tx: hello-from-virtio`.
