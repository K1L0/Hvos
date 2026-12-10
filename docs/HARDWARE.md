# Bare-Metal AMD Ryzen Hardware Bring-Up Guide

This guide documents running **hvOS** directly on physical **AMD Ryzen (`Zen 2`–`Zen 5`)** x86_64 motherboards via a bootable Limine ISO flashed to USB media.

---

## 1. BIOS / UEFI Firmware Requirements

Before booting hvOS on bare metal, verify the following UEFI/BIOS settings:

| Setting | Recommended Value | Notes |
|---|---|---|
| **SVM Mode** (AMD-V) | **Enabled** | Required for `EFER.SVME`, `VMRUN`, `NPT`, and `nRIPs`. Usually under *Advanced -> CPU Configuration*. |
| **IOMMU** | **Enabled** | Recommended for DMA isolation on physical PCIe devices (`NVMe`, `e1000e`). |
| **Secure Boot** | **Disabled** | `target/hvos.iso` carries an unsigned Limine EFI binary (`BOOTX64.EFI`). |
| **Boot Mode** | **UEFI** (or Legacy/CSM) | `target/hvos.iso` is a hybrid UEFI + El Torito BIOS Limine image; UEFI with a linear GOP framebuffer (`1280x800` or `1920x1080`) is recommended. |
| **Above 4G Decoding** | **Enabled** (default) | Ensures 64-bit PCIe BAR0 MMIO windows (`NVMe`, `e1000e`) stay cleanly addressable through the Limine HHDM. |
| **Serial Port (COM1)** | Optional | If the motherboard lacks a legacy SuperIO `0x3F8` UART, hvOS detects the floating `0x3FD` LSR (`0xFF`), skips COM1 I/O without hanging, and paints an early framebuffer status bar on HDMI/DP. |

### Supported AMD CPUs
- **AMD Ryzen 3000 / 4000 (`Zen 2`)**
- **AMD Ryzen 5000 (`Zen 3`)**
- **AMD Ryzen 7000 / 8000 (`Zen 4`)** — verified architecture baseline (`AMD Ryzen 9 7900X` with nested KVM)
- **AMD Ryzen 9000 (`Zen 5`)**

Required CPU features checked at boot (`[cpu]` / `[svm]`):
- `SVM` (`CPUID 0x8000_0001 ECX[2]`), `NPT` (`CPUID 0x8000_000A EDX[0]`), `nRIPs` (`EDX[3]`), `ASID >= 2`.
- Multi-core SMP bring-up parses ACPI `MADT` Type 0 LAPIC entries and brings up Application Processors via `INIT-SIPI-SIPI` (`MAX_CPUS = 32`).
- TSC calibration uses PIT Channel 2 (`0x42`/`0x61`) with CPUID `0x15`/`0x16` and `2.5 GHz` fallbacks (`HVOS_TSC_CAL_OK`).

---

## 2. Supported Physical Hardware

| Subsystem | Supported Device / Interface | Driver | Notes |
|---|---|---|---|
| **Storage** | PCIe **NVMe 1.4 / 2.0** (`class 01:08:02`) | `crates/kernel/src/nvme.rs` | Scans PCI buses `0..8`, maps BAR0 uncached, supports `512 B` and `4096 B` LBAs, polled Admin/IO SQ/CQ. Falls back to `virtio-blk-pci` in VMs. |
| **Networking** | PCIe **Intel `e1000e`** (`8086:10D3` / `8086:100E`) | `crates/kernel/src/e1000e.rs` | Scans PCI buses `0..8`, maps 128 KiB BAR0 uncached, 32-descriptor RX/TX DMA rings, owned exclusively by unprivileged `sys-net` (`CAP_NET_DRV`) with built-in RFC 2131 DHCPv4 client (`DhcpClient`). Falls back to `virtio-net-pci` in VMs. |
| **Display** | UEFI GOP / VBE linear **32 bpp framebuffer** | `crates/kernel/src/fb.rs` | Provided by Limine; `1280x800` and `1920x1080` responsive tabbed/split compositor layouts (`600x700` or `928x1012` HiDPI panes). |
| **Input** | Legacy **PS/2 `i8042`** keyboard & mouse | `crates/kernel/src/hypercall.rs` | Set-1 scancodes + PS/2 3-byte mouse packets. Enable *USB Legacy / PS/2 Emulation* in BIOS if using a USB keyboard on boards that provide it. |
| **Console** | Optional **16550A COM1 (`0x3F8`, 115200 8N1)** | `crates/arch-x86_64/src/serial.rs` | Non-blocking LSR check (`0x3FD == 0xFF` detection + bounded TX spin) ensures headless/no-COM1 boards never hang at boot. |
| **Clock** | **CMOS RTC (`0x70`/`0x71`)** | `crates/kernel/src/sched.rs` | Passed through to `dom0` so Alpine guests receive live UTC (`hvos_epoch=`) for TLS certificate validation. |

---

## 3. Building & Flashing a Bootable USB Drive

### Step 1: Build the Hybrid Bootable ISO

```bash
cargo xtask build-linux-guest
cargo xtask build-alpine-guest
cargo xtask iso --dom0-shell
```

This produces `target/hvos.iso` (hybrid UEFI + Legacy BIOS Limine v11 image with `hvos-kernel` and `dom0.elf`).

### Step 2: Flash to USB (Linux / macOS — `dd`)

Identify your USB block device with `lsblk` (Linux) or `diskutil list` (macOS) — **double-check the target device** so you do not overwrite an internal drive:

```bash
# Linux (replace /dev/sdX with your USB drive, e.g. /dev/sdb)
sudo dd if=target/hvos.iso of=/dev/sdX bs=4M status=progress oflag=sync
sync
```

```bash
# macOS (replace /dev/rdiskN with your USB drive)
diskutil unmountDisk /dev/diskN
sudo dd if=target/hvos.iso of=/dev/rdiskN bs=4m
sync
```

### Step 3: Flash to USB (Windows — `Rufus`)

1. Open **Rufus** and select your USB flash drive under **Device**.
2. Click **SELECT** and choose `target/hvos.iso`.
3. Click **START**. When Rufus prompts for the image mode, choose **Write in DD Image mode** (required so the hybrid Limine GPT/MBR + EFI system partition stays intact).
4. Wait for completion and safely eject the drive.

---

## 4. Bare-Metal Boot & Verification Checklist

1. Plug the USB drive into the AMD Ryzen host and select it from the UEFI Boot Menu (`F8` / `F11` / `F12` depending on vendor).
2. At the Limine menu, select **hvOS**.
3. If a `115200 8N1` COM1 cable is attached, confirm:
   - `[hvos] serial online`
   - `[cpu] vendor=AuthenticAMD ... svm=true`
   - `HVOS_TSC_CAL_OK khz=...`
   - `[smp] N of N CPUs online (bsp apic=0, ap_svm=...)`
   - `[nvme] ... sectors=...`
   - `[e1000e] ... mac=... link=up`
   - `dom0> ` prompt ready.
4. On motherboards without COM1, confirm the top status bar paints immediately on the monitor without hanging, then launch the tabbed workstation (`vm-alpine-desktop --tabs`, press `Ctrl+Shift+Q` or `Ctrl+Alt+Q` to flush NVMe and return to `dom0>`).
5. Run quick hardware probes from `dom0>`:
   - `smp-probe` — verify all physical cores came online.
   - `host-nvme-probe` — verify NVMe read/write/flush (`HVOS_HOST_NVME_OK`).
   - `host-e1000e-probe` — verify Intel `e1000e` MAC and link-up (`HVOS_HOST_E1000E_OK`).
   - `sys-net-test` / `sys-net-dhcp-test` — verify unprivileged `sys-net` (`CAP_NET_DRV`) packet rings and RFC 2131 DHCPv4 lease acquisition.
   - `sys-net-restart` / `vm-alpine-desktop --sysnet-test` — hot-restart the `sys-net` driver domain and reacquire a LAN DHCP lease without interrupting running tabs.
