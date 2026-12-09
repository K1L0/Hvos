# hvOS v1.0.0 Release Guide

hvOS is a bare-metal `x86_64` AMD SVM (AMD-V + NPT) hypervisor written in Rust, featuring a privileged `dom0` shell, inter-VM grant/event channels, virtual PCI/VirtIO devices, a 2D framebuffer compositor, L2 virtual switching with QEMU SLIRP uplink, persistent `ext4` disk slots, and full 128 MiB Alpine Linux containers.

## Architecture & Capabilities
- **Hypervisor Core (Batches 1–6)**: Limine boot, GDT/TSS/IDT, bitmap PMM + kernel heap, AMD SVM VMCB/VMRUN/NPT, LAPIC timer preemption, and `dom0-rt` ELF guest running `hvsh`.
- **IPC & Virtual Devices (Batches 7–14)**: Lock-free SPSC `hvchan` grant rings, virtual interrupts (`V_IRQ`/`EVENTINJ`), CPUID/MSR/vLAPIC/IOAPIC/PIC/ACPI emulation, and legacy/modern VirtIO (`blk`, `console`, `vsock`, `gpu`, `input`, `net`).
- **Compositor & HiDPI Terminals (Batches 15–19, 23)**: Limine framebuffer compositor with per-domain viewports, focus-routed PS/2 HID bridge, non-destructive cursor overlay, `1:1` native-aspect `Hc::DomGpuMode = 40` scanouts (`600x700` on `1280x800`, `928x1012` on `1920x1080`), and freestanding `hvos-fbterm` (`8x16` / `16x32` scaling).
- **Networking, Persistent Storage & Alpine Containers (Batches 20–22, 24–25)**: `NetSwitch` L2 virtual switch + QEMU SLIRP uplink (`Hc::HostNetIo = 37`), `PersistDisk` slots (`Hc::DomSetDisk = 39`, up to 128 MiB disks), deterministic 128 MiB Alpine 3.21.10 `ext4` rootfs with `/etc/ssl/certs/ca-certificates.crt`, CMOS RTC (`0x70`/`0x71`) -> `hvos_epoch=` UTC sync, local `APKINDEX.tar.gz` + upstream HTTPS `apk` repositories, and `cargo xtask live-gui`.

## Build & Run
```bash
# Build guest Linux and 128 MiB Alpine rootfs images
cargo xtask build-linux-guest
cargo xtask build-alpine-guest

# Launch the interactive dual-pane HiDPI Alpine desktop (GTK by default, or --vnc)
cargo xtask live-gui

# Or boot the interactive dom0> serial shell
cargo xtask dom0-shell
```

## Verified KVM Gate Coverage
- **Batches 0–23**: Host unit tests (`mm`, `svm-defs`, `npt`, `gmem`, `hv-abi`, `hvsh`, `elf64`, `linux-boot`, `vlapic`, `ioapic`, `virtio-modern`, `xtask`) and KVM QEMU regression gates (`scripts/gate-*.sh`).
- **Batches 24–25**: Fast parallel KVM regression (`scripts/gate-25.4.sh`) covering `24.0`–`24.3` and `25.0`–`25.3` with zero leaked 4 KiB frames across every run.

## Known Bare-Metal Boundaries
- **Single-core execution**: QEMU runs with `-smp 1` (single BSP vCPU scheduling domains cooperatively/preemptively).
- **QEMU VirtIO PCI devices**: Host uplink (`1af4:1000` `virtio-net-pci`) and persistence disk (`1af4:1001` `virtio-blk-pci`) target QEMU's legacy VirtIO PCI devices; real bare-metal NIC/NVMe drivers are out of scope for `v1.0.0`.
- **Interactive GUI**: Automated gates verify `1:1` HiDPI rendering, focus routing, networking, and persistence headlessly; live GTK/VNC window interaction is left for manual human smoke-testing.
