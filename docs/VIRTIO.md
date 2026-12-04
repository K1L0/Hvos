# Virtual PCI Bus (`0x0CF8`/`0x0CFC`) & Paravirtualized VirtIO Devices

Updated in Batch 14 (cards 14.1-14.3; see the end of section 6) and Batch 13 (cards 13.1-13.3). Sources: `crates/kernel/src/pci.rs`, `virtio.rs`, `virtqueue.rs`, `sched.rs` (IOIO), `crates/virtio-defs`, `crates/dom0-rt/src/shell.rs`.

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

## 6. Batch 13: virtio-pci legacy interrupt path and markers
Sections 1-5 describe the synthetic-domain behaviour, which is unchanged (gate-9.4 / `pci-ls` still print `irq=0x41` / `irq=0x42`). A `DomLoadLinux` guest drives the same devices with Linux's `virtio-pci` legacy driver (`CONFIG_VIRTIO_PCI_LEGACY`, `CONFIG_VIRTIO_BLK`, `CONFIG_VIRTIO_CONSOLE`); nothing new is emulated, the existing registers are enough.
- Discovery: the guest needs the DSDT `PCI0` root to scan bus 0 (docs/ACPI_IRQ.md). It finds `1AF4:1003` (device ID `0x0003`, console) and `1AF4:1001` (device ID `0x0002`, blk) and reads BAR0 (`0xC000` / `0xC040`); BAR relocation is still not honored.
- Interrupt Line (`0x3C`): GSI 11 (console) / GSI 10 (blk) for Linux domains only (`PciBus::set_linux_irq_lines`), `0x41` / `0x42` otherwise.
- Interrupt path: QUEUE_NOTIFY services the queue synchronously, sets `ISR bit 0` and returns the device vector; `sched.rs` converts it to GSI (blk 10, console 11) and injects the IOAPIC-programmed vector if `route_gsi` says the pin is unmasked, via the single `pending_virq` (a later device IRQ overwrites an undelivered one). The guest's handler reads `ISR_STATUS` (`0x13`), which clears it. Interrupts are level-style only in the sense that the guest can re-read ISR; the hypervisor does not re-assert.
- `virtio-blk` with a disk image (13.3): when `LinuxLoadReq.disk_len != 0` the 64 KiB ramdisk is replaced by the read-only image (`VirtioBlk::set_readonly_disk`): capacity at `0x14` = image bytes / 512 (the 128 KiB image gives 256 sectors), `VIRTIO_BLK_T_OUT` returns IOERR, IN beyond the image returns IOERR. Without an image (`disk_len == 0`, all synthetic guests, `virtio-test`) the writable 64 KiB ramdisk and capacity `128` are unchanged.
- Single-extent requirement: `sched.rs` builds the virtio RAM slice from `extents.translate(0, total)`, which is `None` when guest RAM spans two extents; `QUEUE_PFN` is then rejected and no queue exists (the guest hangs on its first request). Linux domains therefore must be created with 16384 pages (docs/LINUX_GUEST.md).
- Markers (printed on ttyS0 by the real-guest `/init`, `REAL_INIT` in `xtask/src/iso.rs`; gates grep these, never dmesg text):
  - `HVOS_VIRTIO_PROBE_OK`: after `/sys/bus/virtio/devices/*/device` shows both `0x0002` (blk) and `0x0003` (console); `/init` polls once a second for up to 100 s. Printed after `HVOS_REAL_LINUX_READY`.
  - `HVOS_VDA_OK`: `/init` waits up to 30 s for `/dev/vda`, mounts it `-t ext4 -o ro` on `/mnt` and `cat`s `/mnt/marker`, whose contents are exactly `HVOS_VDA_OK\n`; so the marker proves a real read through the virtqueue and the interrupt path. Printed after `HVOS_VIRTIO_PROBE_OK` and before the scripted `HVOS_REAL_OK`.

### Batch 14 updates to section 6
- Writable blk (14.2): section 6's read-only statement is superseded. `VIRTIO_BLK_T_OUT` (1) now writes and `VIRTIO_BLK_T_FLUSH` (4) returns OK (memory-backed, so flush does no work) on the frame-backed disk image; `F_RO` and `F_FLUSH` are not advertised. Access beyond the image still returns IOERR. The backing frames are in `Domain.allocs` and freed by `DomDestroy`.
- Multi-extent RAM (14.1): the single-extent requirement in section 6 no longer applies. `virtio::GuestRam` translates GPA ranges per extent (`gmem` `Extents::run` / `covers`) and copies each run through the HHDM, so queues, descriptors and buffers may span extents. `virtqueue.rs` walks queues through `GuestRam` instead of a flat slice.
- virtio-vsock (14.3): `00:03.0`, `1af4:1012`, subsystem ID `0x0013` (virtio type 19, which the legacy Linux driver reads), BAR0 `0xC081` (I/O, ports `0xC080..=0xC0BF`; relocation not honored), GSI 12 (MADT override + DSDT `_PRT`), vector `0x43` for synthetic domains, present in every domain (so `pci-ls` prints a fourth line). Device config at `0x14` is the guest CID (3, u64 LE). The hypervisor serves a stateless echo on host CID 2: `REQUEST` -> `RESPONSE`, `RW` -> same payload, `CREDIT_REQUEST` -> `CREDIT_UPDATE`, `SHUTDOWN`/other -> `RST`; payload <= 4096 per packet, at most 32 queued replies, event queue unused. Guest marker: `HVOS_VSOCK_OK`.

## 7. Batch 15: modern VirtIO 1.0 PCI transport (`crates/virtio-modern`)
Cards 15.0-15.2. Sections 1-6 (legacy I/O-port transport) are unchanged and still serve console/blk/vsock. Graphics details: docs/GRAPHICS.md.
- New devices, present in every domain (`pci-ls` prints extra lines; gate-9.4 greps only the console/blk lines):
  - `00:04.0` virtio-gpu `1af4:1050`, class `0x038000`, revision 1, subsystem `1af4:1100`, GSI 13 (MADT override + fourth DSDT `_PRT` entry), Interrupt Line 13 for `DomLoadLinux` domains else `0x44`.
  - `00:05.0` virtio-input `1af4:1052`, class `0x098000`, subsystem `1af4:1100`, GSI 14 (fifth `_PRT` entry), Interrupt Line 14 for `DomLoadLinux` domains else `0x45`.
- Transport: non-transitional, only `VIRTIO_F_VERSION_1` offered. Each device has its own 64-bit memory BAR4 of 16 KiB (`BAR_SIZE` 0x4000; BAR reset values `0xFE00_0000` for the gpu and `0xFE00_4004` for input; relocation is honoured; the command register's memory-enable bit is not enforced). PCI capabilities (from offset `0x40`) point into BAR4: common cfg @0x0000, ISR @0x1000, device cfg @0x2000, notify @0x3000 (`notify_off_multiplier` 4, queue q at +4q). Queue size up to 64; descriptor/avail/used rings can be anywhere in RAM (`SplitVirtqueue::new_modern` takes explicit GPAs and walks them through `GuestRam`).
- Queues: gpu 0 controlq / 1 cursorq; input 0 eventq / 1 statusq.
- BAR4 lies outside guest RAM and is never mapped in the NPT, so every access takes an `#NPF` that `sched.rs` routes to the device (same path as the vLAPIC/IOAPIC). Linux's modern virtio-pci uses `readb/readw/readl/writeb/writew/writel`, which the 32-bit-only vLAPIC `decode_mov` cannot decode, so BAR4 faults use `virtio_modern::mmio::decode`: `mov`/`movzx` loads, register stores and immediate stores of 1, 2 or 4 bytes, returning the instruction length. The faulting address comes from the `#NPF`; an undecodable instruction takes the existing fatal-NPF path. The vLAPIC/IOAPIC decoders are unchanged.
- Interrupts: a completed request sets ISR bit 0 and raises the device's GSI through the same IOAPIC route / `pending_virq` path as section 6.
- 15.2 fix in `prepare_virq`: vector `0x24` is the stale-COM1 sentinel only when no unmasked IOAPIC pin routes to it. Previously a Linux-assigned `0x24` for virtio-blk (GSI 10) was dropped and the partition scan hung.
- Host tests: `crates/virtio-modern` (listed in `scripts/host-crates.txt`) covers the common-cfg register file, capability bytes, the MMIO decoder, GPU commands and input config.
- Batch 16 (compositor): every domain has its own virtio-gpu (BAR4 state + `Gpu2d`) with a `ScanoutViewport` set by `Hc::DomSetViewport = 33`, so concurrent guests (`vm-gfx-dual`, `vm-app-gui`) flush into disjoint host-fb regions. virtio-input gains focus gating: `virtio::FOCUSED_DOM` (`FOCUS_NONE` = ungated) and the pure rule `virtio_modern::input::focus_allows`; `sched.rs` refreshes `VirtioInput.allowed` before each input BAR write, so unfocused domains get no events (including the EV_LED-triggered sequence). `VirtioInput.delivered` counts events the guest consumed (read via `FOCUS_QUERY`). Only keys (ENTER/ESC/SPACE) are advertised; pointer events are not routed. Used by `win-focus` and `vm-focus-test`.
- Batch 17 (17.0): virtio-input now also advertises `EV_ABS` (`ABS_X` 0, `ABS_Y` 1; `CFG_ABS_INFO` min 0, max 32767, fuzz/flat/res 0) and `BTN_LEFT` (0x110) in `EV_KEY`. The pure `virtio_modern::input::screen_to_viewport_abs(sx, sy, (x, y, w, h))` maps host screen pixels inside a viewport to `0..=32767` (first pixel 0, last pixel 32767) and returns `None` outside; `pointer_events` builds the packets that `Hc::DomSendInput = 35` injects. `vm-ptr-test` clicks the centre of a tiled guest; `app-gfx.img` logs `gfx: ptr EV_ABS x=.. y=.. abs_events=.. BTN_LEFT down=.. up=..`. Linux drops an `EV_ABS` whose value did not change, so a release at the same position reaches the guest as `BTN_LEFT` + `SYN` only.
