# hvOS

A bare-metal x86_64 AMD SVM (AMD-V + NPT) hypervisor written in Rust (`v2.6.0`), featuring SMP multi-core execution (`INIT-SIPI-SIPI`, per-CPU `HSAVE`/ASIDs), multi-vCPU guest SMP (`nproc == 2` via virtual LAPIC `ICR` + dynamic ACPI MADT + parallel AP scheduling), an unprivileged crash-isolated **`sys-net`** driver domain (`CAP_NET_DRV` + `hvchan` SPSC packet rings + RFC 2131 DHCPv4 + bare-metal PCIe Intel **`e1000e`**), Qubes-style zero-trust compartmentalization (`DomCaps`, `sec-audit`, `dom0`-mediated clipboard with `Ctrl+Shift+V` policy-gated paste, default-deny `qrexec` `vm-copy` / `hvos.OpenInDispVM`), a Cyber-Druid `32px` HUD browser-style tabbed compositor (`1264x752` 1:1 `Tabbed` / `Split`, dirty-rect `virtio-gpu` blits, `Ctrl+N` / `[+ TAB]` launcher # hvOS

A `#![no_std]` Rust Type-1 bare-metal hypervisor (**AMD SVM + NPT**) inspired by Qubes OS domain isolation—booting directly on an AMD Ryzen 9 7900X with isolated Linux guests, a 2 GiB XFCE desktop, live internet, HDA audio, and air-gapped VMs.

> **Status:** Experimental research hypervisor (`v3.7.0`, **Apache-2.0**). Verified on bare-metal AMD Ryzen 9 7900X / ASUS TUF hardware and QEMU KVM. **Not security-audited**—do not rely on it for sensitive secrets or production workloads.

<!-- Uncomment once your demo video is uploaded:
**Demo:** [Bare-metal Ryzen 9 7900X walkthrough (60–90s)](https://...)
-->

## Architecture

```text
+------------------------------------------------------------------------+
|  AMD Ryzen 9 7900X (12C/24T) — Limine -> hvos-kernel (#![no_std])      |
|  AMD SVM • NPT (up to 3 GiB/guest) • SMT-aware CorePartition           |
+------------------------------------------------------------------------+
   |             |              |                  |                |
[dom0]       [sys-net]    [sys-firewall]      [1: GUI]          [VAULT]
Core 0       Core 1       policy / NAT        4 vCPUs / 2 GiB   air-gapped
compositor   r8125 2.5G   allow/deny rules    XFCE + Firefox    deny any
HID / HDA    DHCP + ARP   QUIC (udp 443)      virtio-gpu/snd    any any
```

Service domains (`sys-net`, `sys-firewall`, `sys-vpn`) run crash-isolated from guest VMs and exchange frames over `hvchan` shared-memory SPSC grant rings using bounded 64-frame bursts.

## What Works on Bare Metal (Measured)

* **Multi-VM isolation:** `dom0` shell & tabbed compositor (`< 0x01A00000` ELF budget), `[1: GUI]` XFCE desktop (`2048 MiB`, 4 vCPUs pinned across distinct physical cores), `[2: WORK]`, `[+ TAB]` / `[+ DEB]`, and strictly air-gapped `[VAULT]` (`deny any any any`).
* **Live networking:** Realtek `r8125` 2.5GbE (`1000M` link, `tx_err=0 rx_err=0`), real-LAN DHCP, dynamic RFC1918 DNS whitelisting, QUIC (`udp 443`), live `sys-net-restart`, and `net-diag`.
  * Measured on Ryzen 9 7900X: **~20 ms steady ping** to `8.8.8.8`, **~63.1 Mbps down / ~64.3 Mbps up** (Google Speed Test in Firefox ESR).
* **Media, audio & gaming:** Software `virtio-gpu` with 16 ms dirty-rect blit coalescing, `virtio-snd` backed by HDA (ALC897 analog default; HDMI/DP controller routing via `hvos_hda_bdf=` / `hvos_hda_idx=` with pin-sense/ELD detection), live YouTube playback in Firefox ESR, and playable Freedoom (`Ctrl+Shift+D`).
* **Security & verification:** `DomCaps`, `sec-audit`, `dom0`-mediated clipboard (`Ctrl+Shift+V`), verbose `op/dom/err` hypercall diagnostics, **393 unit tests**, and automated QEMU KVM regression gates.

## Hardware & Compatibility

| Target | Status | Notes |
| --- | --- | --- |
| AMD Ryzen 9 7900X / ASUS TUF | Works (bare metal) | `r8125` (`10ec:8125`), ALC897 (`1022:15e3`), USB boot (`hvos_no_nvme=1 hvos_safe_ro=1`) |
| RTX 3090 / AMD iGPU HDMI audio | Experimental | Select via `hvos_hda_bdf=01:00.1` or `0c:00.1` |
| QEMU KVM (`-smp 4`) | CI / dev target | Runs full regression gate suite (`gate-29.2`, `35.0`, `45.3`, `47.0`) |
| Intel VT-x / EPT | Not supported | AMD SVM only |
| NVMe / RW bare-metal storage | Disabled by default | Safe-ro / USB boot defaults (`hvos_no_nvme=1 hvos_safe_ro=1`) |

## Quickstart (QEMU / KVM)

**Prerequisites:** Linux with `/dev/kvm` (AMD-V), `qemu-system-x86_64`, `xorriso`, `mke2fs`/`debugfs`, `openssl`, `gcc`, and Rust nightly (`rustup target add x86_64-unknown-none`).

```bash
# 1. Build guest Linux, Alpine, and desktop rootfs images
cargo xtask build-linux-guest
cargo xtask build-alpine-guest
cargo xtask build-alpine-gui

# 2. Launch the interactive tabbed workstation (GTK default, --vnc, or --gui)
cargo xtask live-gui
cargo xtask live-gui --gui

# 3. Boot the interactive dom0> serial shell under QEMU/KVM
cargo xtask dom0-shell

# 4. Run tests and regression gates
cargo fmt --all --check
cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask
bash scripts/gate-47.0.sh
bash scripts/guard.sh --clean
```

## Bare-Metal Boot Flags

| Flag | Purpose |
| --- | --- |
| `hvos_no_nvme=1` | Skip NVMe probing on bare metal |
| `hvos_safe_ro=1` | Mount host storage read-only |
| `hvos_hda_bdf=<bb:dd.f>` | Force HDA controller by PCI BDF (`01:00.1` RTX 3090 HDMI, `0c:00.1` iGPU HDMI, `0c:00.6` ALC897) |
| `hvos_hda_idx=<n>` | Force HDA controller by PCI scan index (`hvos_hda_bdf=` takes precedence) |

## Key Hotkeys

| Hotkey | Action |
| --- | --- |
| `Ctrl+N` | Open `[+ TAB]` launcher overlay |
| `Ctrl+Shift+D` | Toggle Freedoom tab |
| `Ctrl+Shift+V` | Policy-gated `dom0` clipboard paste |
| `Ctrl+Shift+Q` | Detach back to `dom0>` |

## Current Limitations

* Single-board bare-metal tuning (polled `r8125` I/O; no MSI-X interrupt steering or IOMMU/VFIO GPU passthrough yet).
* Software-only `virtio-gpu` rendering in `[1: GUI]`.
* No formal security audit, opt-in bare-metal persistence, live migration, or power management yet.

## Documentation

Keep your existing doc links here (e.g., Operator & Developer Usage Guide, Bare-Metal AMD Ryzen Hardware Guide, Architecture Book, Project Progress, Hypervisor ABI) and update any `v2.6.0` / `Batches 0–35` references to match `v3.7.0`.

## How This Was Built

Built solo as a systems-engineering and learning project using multi-agent LLM coding workflows, with every change verified through automated host unit tests, QEMU KVM regression gates, and bare-metal boots on a Ryzen 9 7900X.

## License

Licensed under **Apache-2.0** — see `LICENSE`. Third-party components (Limine, Freedoom, Alpine Linux packages) remain under their respective licenses.overlay, `2-vCPU` `256 MiB` `[GUI]` real `Xorg :0`/Openbox `CyberDruid`/xterm/PCManFM with persistent `/home`, `@dispvm`, `Ctrl+Shift+D` playable `fbDOOM` + `freedoom1.wad`, `Ctrl+Shift+Q`), **`virtio-snd` PCM audio** (`00:08.0` `1AF4:1019` -> focus-isolated `dom0` Intel AC97 DMA mixer with live `aplay` & `fbDOOM` SFX), bare-metal PCIe NVMe storage, hybrid UEFI/BIOS USB packaging (`cargo xtask build-usb`), OVMF UEFI Q35 validation, `hw-report` bare-metal diagnostics, `HVOSNVME` LBA 0 safe-probe guard with `nvme-format-hvos`, and full Alpine Linux containers.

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
