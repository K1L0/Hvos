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

## Log hygiene (unchanged)
New log lines never contain "UNHANDLED", "KERNEL PANIC" or "[exc] #". Every earlier batch's gates must still pass.
