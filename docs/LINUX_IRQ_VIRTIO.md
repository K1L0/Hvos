# Batch 13 reference

## Markers, not log-scraping
Every gate in this batch checks for a fixed marker string the guest prints to ttyS0 once it has verified the
thing itself, the same convention as HVOS_REAL_LINUX_READY / HVOS_REAL_OK from Batch 12. Do NOT grep kernel
dmesg text (driver probe messages, version strings) for gate conditions: it is not pinned by any test and
will break silently on an unrelated kernel/BusyBox version bump. Frozen markers for this batch:
  HVOS_TSC_CAL_OK          (13.0) printed by the hypervisor at boot as `HVOS_TSC_CAL_OK khz=<n> source=<pit|cpuid|fallback>`
  HVOS_VIRTIO_PROBE_OK     (13.2) printed by the initramfs init script after both
                                  /sys/bus/virtio/devices/* entries for blk and console exist
  HVOS_VDA_OK              (13.3) printed after /dev/vda is mounted and a marker file on it is read back

## IOAPIC facts already true in this codebase (see crates/ioapic/src/lib.rs)
- `Ioapic::route_gsi` reads ONLY the low byte (vector) and bit 16 (REDIR_MASK_BIT) of the 64-bit redirection
  entry. Delivery mode, destination mode, polarity and trigger-mode bits are not interpreted by this
  function. As implemented (13.1), the hypervisor never masks or deasserts anything itself: on a used-ring push
  `sched.rs` calls `route_gsi(10 or 11)` and, if unmasked, sets the domain's single `pending_virq` to the
  programmed vector; a masked pin just drops the injection (the guest finds the work via ISR / used ring).
  The original plan of "level deassertion by masking" was not needed: the guest clears the condition by reading
  `ISR_STATUS`. There is no EOI, remote-IRR or re-assertion; shared lines would be a follow-up.
- Redirection register for GSI g: low dword at IOWIN after IOREGSEL = 0x10 + 2*g, high dword at + 1.
- `Domain` already owns `pci`, `virtio`, `vlapic`, `pic`, and `ioapic` fields (see crates/kernel/src/domain.rs),
  constructed identically for synthetic and Linux-loaded domains. Card 13.2 is primarily about making the
  EXISTING devices visible to Linux's virtio-pci driver (config space + BAR0) and firing the existing
  `route_gsi` path on used-ring pushes, not about constructing new per-device state.

## Card 13.4 scope note
The live-keystroke `vm-linux-live` path (human types `ls`/`uname` at a real terminal, escapes with Ctrl-])
cannot be driven by `cargo xtask test-qemu --input`, which replays a fixed script before the guest starts and
has no notion of a human reacting to prompts. Its gate therefore covers ONLY the scripted regression
(`vm-linux-real` still passes); the interactive path is human-verified, documented as such in docs/DOM0.md,
and is not a CI gate. Do not invent a fake "automated" test for it.

## Card 13.3: read-only disk image behind virtio-blk
Format: ext2-format image, 128 KiB (128 x 1 KiB blocks, 16 inodes), label `hvosvda`, built by
`cargo xtask build-linux-guest` with the host `mke2fs -t ext2 -d <stage dir>` (e2fsprogs >= 1.43) into
`target/linux-guest/disk-real.img`. The root holds one file, `/marker`, whose bytes are exactly
`HVOS_VDA_OK\n`. The guest mounts it with `CONFIG_EXT4_FS=y` (`mount -t ext4 -o ro`; no journal, so the ext4
driver treats it as ext2). `CONFIG_BLK_DEV=y` is also required: without it `CONFIG_VIRTIO_BLK` is not
selectable under `allnoconfig`, and no `vda` exists even though the PCI device is probed.

Backing layout: no second device. The image is served by the SAME virtio-blk (I/O BAR 0xC040, GSI 10), so
the guest sees it as `/dev/vda` and capacity = image size / 512. Delivery: dom0 `vm-linux-real` embeds
`disk-real.img` (`include_bytes!`) and passes it as `LinuxLoadReq.disk_gpa/disk_len`; `DomLoadLinux` copies it
into a fresh contiguous frame range (`linux_loader::install_disk`), never maps it into the guest NPT, and
appends the allocation to `Domain.allocs`, so `DomDestroy` frees it (gate-13.3 compares `mem: free=` before
and after). With a disk image, writes (`VIRTIO_BLK_T_OUT`) fail with IOERR; without one the blk device is the
old 64 KiB RAM disk (gate-9.4 unchanged).

Guest side: `/init` waits (<= 30 s) for `/dev/vda`, mounts it on `/mnt` read-only and `cat`s `/mnt/marker`,
printing `HVOS_VDA_OK` after `HVOS_VIRTIO_PROBE_OK` and before the scripted `HVOS_REAL_OK`.

Two things the first real block I/O needed (see DECISIONS.md, 13.3):
- The DSDT now has a static `_PRT` (slot 1 INTA -> GSI 11, slot 2 INTA -> GSI 10). Without it Linux used the
  legacy ISA IRQ 10 (8259 path, which has no delivery) and the partition-scan read never completed.
- virtio maps guest RAM from GPA 0 as ONE slice, so a Linux guest's RAM must be a single extent:
  `vm-linux-real` creates its domain with 16384 pages (64 MiB; `MAX_MEM_PAGES` raised to 16384) so the loader's
  RAM growth is a no-op. Domains that grow through two extents get no virtio queues.

## Log hygiene (unchanged)
New log lines never contain "UNHANDLED", "KERNEL PANIC" or "[exc] #". Every earlier batch's gates must still pass.

## Batch 13 corrections found while implementing (13.0-13.4)
Where the plan in this document or the card differed from what shipped; code and docs/ACPI_IRQ.md, docs/VIRTIO.md, docs/LINUX_GUEST.md are authoritative.
- 13.2 was not only "make the devices visible": Linux's virtio-pci driver also needed ACPI changes. The FADT now names a DSDT (`PCI0` host bridge, AML 69 bytes) and PM1a event/control blocks (ports `0x600`/`0x604`). Without the DSDT ACPICA oopsed (`dsdt_index = -1`); without PM1 blocks the interpreter did not start and PCI INTx was unroutable; `HW_REDUCED_ACPI` broke the PM timer (and TSC calibration), so it was rejected.
- Interrupt Line vs GSI: gate-9.4 pins `pci-ls` `irq=0x41/0x42`, so the PCI Interrupt Line is GSI 10/11 only for `DomLoadLinux` domains (`PciBus::set_linux_irq_lines`). Synthetic domains keep `0x41/0x42`.
- 13.3 added a static `_PRT` to the DSDT (slot 1 INTA -> GSI 11, slot 2 INTA -> GSI 10) in addition to the 13.1 MADT overrides (IRQ 10/11 -> GSI 10/11, flags `0xF`, `MADT_LEN` 94). Without `_PRT` Linux fell back to ISA IRQ 10 and block I/O hung.
- Single-extent RAM (13.3, section above) is also why `MAX_MEM_PAGES` is 16384 and `vm-linux-real`/`vm-linux-live` create 64 MiB up front. `sched.rs` was deliberately not changed.
- Disk size: `DISK_BLOCKS` = 128 x 1 KiB blocks (128 KiB), so the guest sees 256 sectors. `LinuxLoadReq` is 72 bytes (`disk_gpa` at 56, `disk_len` at 64); `disk_len` <= 4 MiB. The "128 KiB" wording above means this, not 128 sectors.
- `/init` polls for the virtio devices for up to 100 s and for `/dev/vda` up to 30 s.
- 13.4 human verification (passed, after a `shell.rs` read-buffer fix) and known UART quirks are in docs/LINUX_GUEST.md section 7 and docs/DECISIONS.md. The scope note above stands: the interactive path is not a CI gate.
- The Batch 13 gates remain marker-based. gate-13.5 itself only checks that the five docs mention "Batch 13" and re-runs the Batch 3 and 10-12 gates.
