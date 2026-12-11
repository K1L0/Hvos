# Bare-Metal Hardware & Bootable USB Guide (`hvOS v2.6.0`)

`hvOS` targets 64-bit AMD processors with **AMD-V (SVM)** and **Nested Page Tables (NPT)** (AMD Ryzen Zen 2 through Zen 5, EPYC, or QEMU/KVM `-cpu host`).

## 1. Building the Hybrid UEFI + Legacy BIOS USB Image
- Build rootfs: `cargo xtask build-alpine-gui`
- Build USB image: `cargo xtask build-usb --with-gui-rootfs` (outputs `target/hvos-usb.img` with FAT32 `HVOS-ESP` + 1 MiB `HVOS-BIOS-BOOT`).

## 2. Flashing `target/hvos-usb.img` to a USB Flash Drive
- **Linux / WSL2 (`dd`):** `sudo dd if=target/hvos-usb.img of=/dev/sdX bs=4M status=progress oflag=sync && sync`
- **Windows (Rufus):** Select `target/hvos-usb.img` and choose **Write in DD Image mode**.

## 3. Required BIOS / UEFI Settings (AMD Ryzen Zen 2–5)
- **SVM Mode:** Enabled
- **Secure Boot:** Disabled
- **CSM:** Disabled (UEFI boot recommended)
- **Above 4G Decoding:** Enabled

## 4. Bare-Metal Diagnostics (`hw-report`) & NVMe Safe-Probe Guard
- Run `hw-report` at `dom0>` to verify CPU/SVM, TSC calibration, RAM, PCIe ECAM (`MCFG`), NVMe `safe_ro`, and NIC link (`HVOS_HW_REPORT_OK`).
- Physical NVMe drives without the LBA 0 `HVOSNVME` header default to read-only (`safe_ro = true`). Unlock a dedicated test drive with `nvme-format-hvos --confirm`.
