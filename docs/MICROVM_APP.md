# Batch 14 reference — MicroVM & Containerized App Foundations

## Frozen markers
Every gate checks for fixed marker strings printed to ttyS0 by the guest or dom0 shell:
  HVOS_BLK_RW_OK    (14.2) printed after Linux mounts /dev/vda read-write, writes a file, syncs, and reads it back
  HVOS_VSOCK_OK     (14.3) printed after guest virtio-vsock driver probes and completes a host<->guest echo handshake
  HVOS_APP_OK       (14.4) printed by an isolated microVM app payload launched via `vm-app` in dom0

## Design notes
- 14.0 fixes the two Card 13.4 quirks: byte-immediate UART16550 TX flushing (no more line-buffered echo lag in `vm-linux-live`) and silencing COM1 IRQ 4 when Linux unbinds ttyS0 during `poweroff -f` (no more vector 0.36 storm).
- 14.1 replaces the single-contiguous-RAM-slice assumption in `sched.rs`/`virtio.rs` with extent-aware GPA->HVA translation so multi-extent guests (128+ MiB) can use virtio queues cleanly.
- 14.2 enables `VIRTIO_BLK_T_OUT` and `VIRTIO_BLK_T_FLUSH` against the domain's backing frames (in-memory writable ext2 image, freed on `DomDestroy`).
- 14.3 adds a legacy PCI `virtio-vsock` device (PCI device ID 0x1012, GSI 12) for fast host<->guest stream messaging without an IP stack.
- 14.4 adds `vm-app` to `dom0` shell: boots an isolated microVM app image, captures `HVOS_APP_OK`, and tears down with zero leaked frames.
