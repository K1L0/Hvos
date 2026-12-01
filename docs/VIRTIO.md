# Virtual PCI Bus (`0x0CF8`/`0x0CFC`) & Paravirtualized VirtIO Devices

Sources: `crates/kernel/src/pci.rs`, `virtio.rs`, `virtqueue.rs`, `sched.rs` (IOIO), `crates/virtio-defs`, `crates/dom0-rt/src/shell.rs`.

## 1. Virtual PCI Configuration Space (`0x0CF8` / `0x0CFC`)
- Each `Domain` owns a `PciBus` (config mechanism #1). The VMCB IOIO intercept handles ports `0x0CF8..=0x0CFF`; only non-string, non-REP accesses of size 1/2/4 are supported (anything else: `[p3] unexpected exit`, Fatal).
- `0x0CF8` (`CONFIG_ADDRESS`, R/W, byte/word/dword): bit 31 Enable, bits 23:16 Bus, 15:11 Device, 10:8 Function, 7:2 Register (dword index; bits 1:0 are read back as written but ignored for decode).
- `0x0CFC..=0x0CFF` (`CONFIG_DATA`, byte/word/dword at `0x0CFC + n`): reads/writes the selected config dword at byte lane `n`. Reads return all-ones when Enable=0, Bus != 0, Function != 0, or the slot is empty; bytes beyond the end of the dword also read as ones. Writes to such targets are ignored.
- Populated slots on Bus 0 (Function 0 only, single-function, header type 0, revision 0):
  - `00:00.0` host bridge: vendor `0x8086`, device `0x1237`, class `0x060000`, no BAR.
  - `00:01.0` virtio-console: `1AF4:1003`, subsystem `1AF4:0003`, class `0x078000`, BAR0 `0xC001` (I/O, 64 bytes at `0xC000`), Interrupt Line `0x41`, Interrupt Pin INTA (`0x3C = 0x0141`).
  - `00:02.0` virtio-blk: `1AF4:1001`, subsystem `1AF4:0002`, class `0x018000`, BAR0 `0xC041` (I/O, 64 bytes at `0xC040`), Interrupt Line `0x42`, Interrupt Pin INTA (`0x3C = 0x0142`).
- Implemented config registers: `0x00` vendor/device, `0x04` command (R/W, 16 bits stored; status reads 0), `0x08` class<<8, `0x0C` header (0), `0x10` BAR0, `0x2C` subsystem, `0x3C` interrupt. All other registers read 0 and ignore writes.
- BAR sizing: writing `0xFFFF_FFFF` to BAR0 stores `(val & 0xFFFF_FFC0) | 1`, so the read-back is `0xFFFF_FFC1`. IMPORTANT: relocation is NOT honored; the devices always decode `0xC000..=0xC03F` (console) and `0xC040..=0xC07F` (blk) regardless of the BAR value.

## 2. Legacy VirtIO I/O Register Map (`BAR0 + offset`)
Ports `0xC000..=0xC07F` are intercepted (console `0xC000`, blk `0xC040`); offsets below are relative to the device base (`0..0x40`). Reads are assembled bytewise (any size 1/2/4). Writes are matched on the exact register offset (a write must start at the register's offset; only the value, truncated as noted, is used).
- `0x00` `DEVICE_FEATURES` (R): always 0 (no features offered).
- `0x04` `GUEST_FEATURES` (R/W 32): stored and read back; no effect.
- `0x08` `QUEUE_PFN` (R/W 32): writing creates the split virtqueue for the queue chosen by `QUEUE_SELECT` (`gpa >> 12`). A PFN of 0, or a queue footprint outside guest RAM, leaves the queue unset (reads back 0). Reads return the PFN of the selected queue (0 if unset).
- `0x0C` `QUEUE_SIZE` (R 16): `64` for valid queue indexes (console: 0 and 1; blk: 0), `0` otherwise. Writes ignored.
- `0x0E` `QUEUE_SELECT` (R/W 16): selected queue index.
- `0x10` `QUEUE_NOTIFY` (W 16): processes the queue `val` synchronously inside the OUT. Console services only queue 1 (TX); blk services only queue 0. Other values do nothing.
- `0x12` `DEVICE_STATUS` (R/W 8): writing 0 resets the device (features, queues, selection, ISR); any other value is stored as written. No validation of ACKNOWLEDGE/DRIVER/DRIVER_OK.
- `0x13` `ISR_STATUS` (R 8): bit 0 set after a queue completed work; reading returns it and clears it.
- `0x14..` device config (R): console has none (reads 0); blk has the 64-bit little-endian capacity in 512-byte sectors at `0x14..=0x1B` (`128` = 64 KiB), other bytes read 0.
- Interrupts: when a notify completes at least one request the device sets `ISR bit 0` and the domain's `pending_virq` becomes the device vector (console `0x41`, blk `0x42`); delivery follows the Batch 8 rules (docs/VIRQ.md). A single pending vector is kept, so a later device IRQ overwrites an undelivered one.

## 3. Split Virtqueue (`crates/virtio-defs` & `crates/kernel/src/virtqueue.rs`)
- Queue size is fixed at `64` (`QUEUE_SIZE`). From `base = pfn << 12`:
  - Descriptor table at `base`: 64 x 16 bytes (`addr: u64`, `len: u32`, `flags: u16`, `next: u16`). Flags: `NEXT = 1`, `WRITE = 2` (device-writable).
  - Available ring at `base + 64*16`: `flags: u16`, `idx: u16`, `ring: [u16; 64]`.
  - Used ring at the next 4096-byte boundary after the avail ring: `flags: u16`, `idx: u16`, `ring: [{id: u32, len: u32}; 64]`.
- A queue is rejected (`None`) when the PFN is 0 or the whole footprint is not inside guest RAM. Every descriptor address/length is bounds-checked against RAM (`0..ram_bytes`; guest RAM is one contiguous extent at GPA 0). Chain length is capped at the queue size to defeat loops; malformed chains are consumed and skipped (not completed), and nothing is ever read or written outside RAM.

## 4. Devices
- virtio-console (queue 1 = TX): each popped chain's device-readable segments are concatenated (max 256 bytes), non-printable bytes become `?`, `\n`/`\r` become newline, trailing newlines are trimmed and the rest are joined with ` | `. The device prints `[virtio-console] (d<id>) <text>` on the hypervisor serial log and completes the chain with `len 0`. Queue 0 (RX) can be configured but is never filled.
- virtio-blk (queue 0): request = header descriptor (16 bytes, device-readable: `type: u32`, `reserved: u32`, `sector: u64`), one or more data descriptors, and a final status byte descriptor. `type 0` (IN) reads into device-writable buffers, `type 1` (OUT) writes from device-readable buffers; other types return status `2` (UNSUPP). Wrong buffer direction, fewer than 2 descriptors, a short/writable header, or access beyond the disk return status `1` (IOERR); success is `0`. The ramdisk is 64 KiB (128 sectors), zero-filled and allocated on the first request. The used length is the bytes read for IN, 0 for OUT.

## 5. `dom0>` Commands & Gate Expectations (`9.4`)
- `pci-ls`: reads vendor/device via `0x0CF8`/`0x0CFC` for slots 0..7 and prints one line per populated slot as `00:<dev>.0 <vendor>:<device> <name>`; virtio (vendor `1af4`) lines append ` bar0=0x<bar&~3> irq=0x<line>`. Expected:
    00:00.0 8086:1237 unknown
    00:01.0 1af4:1003 virtio-console bar0=0xc000 irq=0x41
    00:02.0 1af4:1001 virtio-blk bar0=0xc040 irq=0x42
- `virtio-test`: creates a domU running the `virtio-test` payload (PCI scan, blk write/read of sector 0, console TX). The payload reports through a grant page at GPA `0x80000`; dom0 maps it, destroys the domU and prints `virtio-blk ok: sector0=hvos-virtio-blk` and `virtio-console tx: hello-from-virtio` (or `virtio-blk FAILED` / `virtio-console FAILED`, or `virtio-test did not finish`).
