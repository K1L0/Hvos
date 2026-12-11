# hvOS

A bare-metal x86_64 AMD SVM (AMD-V + NPT) hypervisor written in Rust (`v2.6.0`), featuring SMP multi-core execution (`INIT-SIPI-SIPI`, per-CPU `HSAVE`/ASIDs), multi-vCPU guest SMP (`nproc == 2` via virtual LAPIC `ICR` + dynamic ACPI MADT + parallel AP scheduling), an unprivileged crash-isolated **`sys-net`** driver domain (`CAP_NET_DRV` + `hvchan` SPSC packet rings + RFC 2131 DHCPv4 + bare-metal PCIe Intel **`e1000e`**), Qubes-style zero-trust compartmentalization (`DomCaps`, `sec-audit`, `dom0`-mediated clipboard with `Ctrl+Shift+V` policy-gated paste, default-deny `qrexec` `vm-copy` / `hvos.OpenInDispVM`), a Cyber-Druid `32px` HUD browser-style tabbed compositor (`1264x752` 1:1 `Tabbed` / `Split`, dirty-rect `virtio-gpu` blits, `Ctrl+N` / `[+ TAB]` launcher overlay, `2-vCPU` `256 MiB` `[GUI]` real `Xorg :0`/Openbox `CyberDruid`/xterm/PCManFM with persistent `/home`, `@dispvm`, `Ctrl+Shift+D` playable `fbDOOM` + `freedoom1.wad`, `Ctrl+Shift+Q`), **`virtio-snd` PCM audio** (`00:08.0` `1AF4:1019` -> focus-isolated `dom0` Intel AC97 DMA mixer with live `aplay` & `fbDOOM` SFX), bare-metal PCIe NVMe storage, hybrid UEFI/BIOS USB packaging (`cargo xtask build-usb`), OVMF UEFI Q35 validation, `hw-report` bare-metal diagnostics, `HVOSNVME` LBA 0 safe-probe guard with `nvme-format-hvos`, and full Alpine Linux containers.

## 60-Second Quickstart

**Prerequisites:** Linux with `/dev/kvm` (AMD-V), `qemu-system-x86_64`, `xorriso`, `mke2fs`/`debugfs`, `openssl`, `gcc`, and Rust `nightly` (`rustup target add x86_64-unknown-none`).

```bash
# 1. Build guest Linux, Alpine, and optional Xorg/Openbox GUI rootfs images
cargo xtask build-linux-guest
cargo xtask build-alpine-guest
cargo xtask build-alpine-gui

# 2. Launch the interactive tabbed Alpine workstation (GTK by default, --vnc, or --gui for 256 MiB Xorg/Openbox)
cargo xtask live-gui
cargo xtask live-gui --gui

# 3. Boot the interactive dom0> serial shell under QEMU/KVM
cargo xtask dom0-shell

# 4. Run the full polished Cyber-Druid workstation showcase (2-vCPU [GUI] Xorg/CyberDruid + [VAULT] + [DISP] fbDOOM + AC97 audio)
bash scripts/gate-34.3.sh
```

## Documentation

- **[Operator & Developer Usage Guide](docs/USAGE.md)** — prerequisites, ISO building, QEMU modes (`live-gui`, `dom0-shell`, `test-qemu`), desktop/tab/clipboard hotkeys (`Ctrl+N`, `Ctrl+Shift+D`, `Ctrl+Shift+V`, `Ctrl+Shift+Q`), and complete `dom0>` command reference (`tab-open <zone> [cli|xorg|doom]`, `doom-tab`, `vm-theme-hud-test`, `vm-perf-bench`, `vm-qol-test`, `vm-alpine-desktop --gui` / `--smp-test` / `--apps-test` / `--showcase-test`, `vm-snd-*`, `vm-audio-test`, `sys-net-*`).
- **[Bare-Metal AMD Ryzen Hardware Guide](docs/HARDWARE.md)** — `Zen 2`–`Zen 5` BIOS/UEFI settings (`SVM Mode`, `IOMMU`), supported physical hardware (`NVMe`, `Intel e1000e`, headless COM1 fallback), and USB flash imaging (`dd` / `Rufus`).
- **[Architecture Book](docs/BOOK.md)** — 21-chapter technical deep dive covering boot, AMD SVM, VirtIO, Alpine containers, HiDPI compositor, SMP bring-up, bare-metal NVMe storage, Qubes-style zero-trust isolation, tabbed microVMs (`@dispvm`), compartmentalized `sys-net`/`e1000e`, real `Xorg`/`Openbox` + playable `fbDOOM` (`freedoom1.wad`), multi-vCPU guest SMP, `virtio-snd` PCM audio with focus-isolated AC97 mixing, Cyber-Druid HUD, dirty-rect scanout blits & workstation QOL, and **Chapter 21: Bootable UEFI/BIOS USB Packaging, Q35/OVMF Bring-Up & Bare-Metal Safeguards**.
- **[v1.0.0 Release Guide](docs/RELEASE_v1.0.0.md)** — architecture, capabilities, verified KVM gate coverage, and bare-metal boundaries.
- **[Project Progress](docs/PROGRESS.md)** — batch-by-batch milestone log and gate results (Batches 0–35).
- **[Hypervisor ABI](docs/ABI.md)** — hypercalls, structs, and memory layouts.
