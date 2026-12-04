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

## Batch 14 implementation details (14.0-14.4)
- 14.0 `sched.rs::prepare_virq`: drops a stale COM1 vector `0x24` (IRQ 4) when `uart.irq_pending()` is false. After `poweroff -f` Linux unbinds ttyS0 with IER cleared, so the old vector 0.36 storm no longer occurs. `uart16550.rs` is byte-immediate: the `[linux-ttyS0] (d<id>) ` prefix opens a line and each THR byte is printed as it arrives (`\r` dropped, `\n` ends the line); `flush()` terminates a partial line on halt. Typed characters and the prompt in `vm-linux-live` appear without waiting for Enter.
- 14.1 `virtio::GuestRam` replaces the single `extents.translate(0, total)` slice. It walks the domain's extents (`gmem` `Extents::run` / `covers`), copying per extent run through the HHDM, so rings, descriptors and buffers may span adjacent or separate extents.
- 14.2 virtio-blk accepts `VIRTIO_BLK_T_OUT` (1) and `VIRTIO_BLK_T_FLUSH` (4) against the domain's frame-backed image (memory-backed, so FLUSH completes OK with no work; `F_RO`/`F_FLUSH` are not advertised). The frames are tracked in `Domain.allocs` and freed by `DomDestroy`. `/init` remounts `/dev/vda` rw, writes a file, syncs, reads it back and prints `HVOS_BLK_RW_OK`.
- 14.3 `virtio-vsock`: slot `00:03.0`, `1af4:1012`, BAR0 `0xC081` (ports `0xC080..=0xC0BF`), GSI 12 (MADT override + third DSDT `_PRT` entry), vector `0x43` for synthetic domains. Guest CID 3; the stateless echo service on host CID 2 port 1234 returns each payload unchanged. `/bin/vsock-ping` drives it and `/init` prints `HVOS_VSOCK_OK`.
- 14.4 `app-hello.img` (ext2, `/app/run` mode 0755 printing `HVOS_APP_OK`) is built by `cargo xtask build-linux-guest`. The `vm-app` dom0 command boots the real Linux guest with `hvos.app=/app/run` on its command line and `app-hello.img` as disk; `/init` mounts `/dev/vda`, execs `/mnt$app`, syncs, unmounts and runs `poweroff -f`. dom0 then destroys the domain, so the `mem` free count returns to its baseline.
- Frozen markers in order: `HVOS_BLK_RW_OK` (14.2), `HVOS_VSOCK_OK` (14.3), `HVOS_APP_OK` (14.4).
