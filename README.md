# hvOS

A bare-metal x86_64 AMD SVM (AMD-V + NPT) hypervisor written in Rust, featuring SMP multi-core execution (`INIT-SIPI-SIPI`, per-CPU `HSAVE`/ASIDs), Qubes-style zero-trust compartmentalization (`DomCaps`, `sec-audit`, `dom0`-mediated clipboard, default-deny `qrexec` `vm-copy`), a privileged `dom0` shell, inter-VM grant/event channels, virtual PCI/VirtIO devices, bare-metal PCIe NVMe storage, a 2D framebuffer compositor, L2 virtual switching with QEMU SLIRP uplink, persistent `ext4` disk slots, and full Alpine Linux containers.

## 60-Second Quickstart

**Prerequisites:** Linux with `/dev/kvm` (AMD-V), `qemu-system-x86_64`, `xorriso`, `mke2fs`/`debugfs`, `openssl`, `gcc`, and Rust `nightly` (`rustup target add x86_64-unknown-none`).

```bash
# 1. Build guest Linux & Alpine rootfs images (cached after first run)
cargo xtask build-linux-guest
cargo xtask build-alpine-guest

# 2. Launch the interactive dual-pane HiDPI Alpine desktop (GTK by default, or --vnc)
cargo xtask live-gui

# 3. Boot the interactive dom0> serial shell under QEMU/KVM
cargo xtask dom0-shell

# 4. Or run an automated full-device test (with SLIRP uplink, 10.0.2.100 repo, and persist disk)
cargo xtask iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name demo --kvm --timeout 120 \
  --input '\r\r\rmem\nvm-alpine-desktop --self-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_ALPINE_DESKTOP_OK --expect bye
```

## Documentation

- **[Operator & Developer Usage Guide](docs/USAGE.md)** — prerequisites, ISO building, QEMU modes (`live-gui`, `dom0-shell`, `test-qemu`), desktop/clipboard hotkeys, and complete `dom0>` command reference (including SMP, NVMe, and zero-trust `qrexec` commands).
- **[Architecture Book](docs/BOOK.md)** — 14-chapter technical deep dive covering boot, AMD SVM, VirtIO, Alpine containers, HiDPI compositor, SMP bring-up, bare-metal NVMe storage, Qubes-style zero-trust isolation, and browser-style tabbed microVMs (`@dispvm`).
- **[v1.0.0 Release Guide](docs/RELEASE_v1.0.0.md)** — architecture, capabilities, verified KVM gate coverage (Batches 0–26), and bare-metal boundaries.
- **[Project Progress](docs/PROGRESS.md)** — batch-by-batch milestone log and gate results.
- **[Hypervisor ABI](docs/ABI.md)** — hypercalls, structs, and memory layouts.
