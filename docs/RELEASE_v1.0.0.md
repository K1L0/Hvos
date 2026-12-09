# hvOS v1.0.0 Release Guide

hvOS is a bare-metal `x86_64` AMD SVM (AMD-V + NPT) hypervisor written in Rust, featuring a privileged `dom0` shell, inter-VM grant/event channels, virtual PCI/VirtIO devices, a 2D framebuffer compositor, L2 virtual switching with QEMU SLIRP uplink, persistent `ext4` disk slots, and full 128 MiB Alpine Linux containers.

## Architecture & Capabilities
- **Hypervisor Core (Batches 1–6, 26)**: Limine boot, GDT/TSS/IDT, bitmap PMM + kernel heap, AMD SVM VMCB/VMRUN/NPT, ACPI MADT SMP bring-up (`INIT-SIPI-SIPI`), per-CPU `HSAVE`/ASIDs, `IrqSpinLock` concurrent AP scheduler, and `dom0-rt` ELF guest running `hvsh`.
- **IPC & Virtual Devices (Batches 7–14)**: Lock-free SPSC `hvchan` grant rings, virtual interrupts (`V_IRQ`/`EVENTINJ`), CPUID/MSR/vLAPIC/IOAPIC/PIC/ACPI emulation, and legacy/modern VirtIO (`blk`, `console`, `vsock`, `gpu`, `input`, `net`).
- **Compositor & HiDPI Terminals (Batches 15–19, 23)**: Limine framebuffer compositor with per-domain viewports, focus-routed PS/2 HID bridge, non-destructive cursor overlay, `1:1` native-aspect `Hc::DomGpuMode = 40` scanouts (`600x700` on `1280x800`, `928x1012` on `1920x1080`), and freestanding `hvos-fbterm` (`8x16` / `16x32` scaling).
- **Networking, Persistent Storage & Alpine Containers (Batches 20–22, 24–26)**: `NetSwitch` L2 virtual switch + QEMU SLIRP uplink (`Hc::HostNetIo = 37`), `PersistDisk` slots (`Hc::DomSetDisk = 39`, up to 128 MiB disks), bare-metal PCIe NVMe 1.4/2.0 storage driver (`crates/kernel/src/nvme.rs`) with `virtio-blk-pci` fallback, deterministic 128 MiB Alpine 3.21.10 `ext4` rootfs with `/etc/ssl/certs/ca-certificates.crt`, CMOS RTC (`0x70`/`0x71`) -> `hvos_epoch=` UTC sync, local `APKINDEX.tar.gz` + upstream HTTPS `apk` repositories, and `cargo xtask live-gui`.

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
- **Batches 24–26**: Fast parallel KVM regressions (`scripts/gate-25.4.sh` covering `24.0`–`25.3` and `scripts/gate-26.4.sh` covering `25.0`–`26.3`, including `-smp 4` + bare-metal NVMe) with zero leaked 4 KiB frames across every run.

## Known Bare-Metal Boundaries
- **Host Networking**: Host uplink (`1af4:1000` `virtio-net-pci`) targets QEMU's legacy VirtIO PCI NIC (bare-metal storage supports PCIe NVMe `01:08:02` natively with `virtio-blk-pci` fallback).
- **Interactive GUI**: Automated gates verify `1:1` HiDPI rendering, focus routing, networking, SMP scheduling, and NVMe persistence headlessly; live GTK/VNC window interaction is left for manual human smoke-testing.
