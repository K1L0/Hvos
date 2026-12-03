# Batch 13 reference

## Markers, not log-scraping
Every gate in this batch checks for a fixed marker string the guest prints to ttyS0 once it has verified the
thing itself, the same convention as HVOS_REAL_LINUX_READY / HVOS_REAL_OK from Batch 12. Do NOT grep kernel
dmesg text (driver probe messages, version strings) for gate conditions: it is not pinned by any test and
will break silently on an unrelated kernel/BusyBox version bump. Frozen markers for this batch:
  HVOS_TSC_CAL_OK          (13.0) printed with the calibrated kHz value alongside it
  HVOS_VIRTIO_PROBE_OK     (13.2) printed by the initramfs init script after both
                                  /sys/bus/virtio/devices/* entries for blk and console exist
  HVOS_VDA_OK              (13.3) printed after /dev/vda is mounted and a marker file on it is read back

## IOAPIC facts already true in this codebase (see crates/ioapic/src/lib.rs)
- `Ioapic::route_gsi` reads ONLY the low byte (vector) and bit 16 (REDIR_MASK_BIT) of the 64-bit redirection
  entry. Delivery mode, destination mode, polarity and trigger-mode bits are not yet interpreted by this
  function. Level-triggered deassertion for Batch 13 is therefore done by MASKING the entry (bit 16), not by
  tracking a separate assert/deassert line. If true level-sensitive semantics are needed later (shared IRQ
  lines, EOI-based reassertion), that is a follow-up, not part of this batch.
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
