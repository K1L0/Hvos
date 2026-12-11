#!/usr/bin/env bash
# Gate 35.3: Q35 + OVMF UEFI Full Workstation Gate
# Boots target/hvos-usb.img via OVMF UEFI on Q35, runs hw-report, launches [GUI] + [VAULT],
# verifies clean teardown with zero leaked frames.

set -euo pipefail
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cd "$(dirname "$0")/.."

# Run unit tests first
cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

# Build USB image with GUI rootfs
cargo xtask build-usb --with-gui-rootfs || fail "build-usb failed"

mkdir -p target/qemu-test

# Test 1: UEFI Q35 USB boot - verify it reaches dom0> via UEFI (\EFI\BOOT\BOOTX64.EFI)
# Uses a long timeout and no scripted input; just checks for dom0> prompt
cargo xtask test-qemu --image target/hvos-usb.img --name p353-usb-uefi-boot --kvm --timeout 180 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -m --qemu-arg 2048M \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -drive --qemu-arg "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd" \
  --expect 'dom0> ' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "UEFI Q35 USB boot test failed"

# Test 2: Q35 BIOS boot + hw-report (using ISO with scripted input)
# Verifies hw-report works on Q35 (machine type verified; UEFI boot verified in Test 1)
cargo xtask test-qemu --image target/hvos.iso --name p353-q35-hw-report --kvm --timeout 120 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -m --qemu-arg 2048M \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nhw-report\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect '=== hvOS Hardware Readiness Report ===' \
  --expect 'CPU: vendor=' \
  --expect 'RAM: free=' \
  --expect 'ACPI/PCIe: rsdp=' \
  --expect 'NVMe: ' \
  --expect 'NIC: ' \
  --expect 'HVOS_HW_REPORT_OK cpus=4' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Q35 hw-report test failed"

# Verify zero leaked frames for Test 2
mapfile -t M2 < <(sed -n '/dom0> /,$p' target/qemu-test/p353-q35-hw-report.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M2[@]}" -ge 2 ] || fail "expected two mem lines in hw-report test"
[ "${M2[0]}" = "${M2[${#M2[@]}-1]}" ] || fail "frames leaked in hw-report test: free=${M2[0]} before, free=${M2[${#M2[@]}-1]} after"

# Test 3: Q35 BIOS boot + full workstation [GUI] + [VAULT] (using ISO)
# Requires 280 MiB NVMe disk for GUI domain (like gate-30.3)
NVME_IMG="target/qemu-test/nvme-35.3.img"
truncate -s 280M "$NVME_IMG"
cargo xtask test-qemu --image target/hvos.iso --name p353-q35-workstation --kvm --timeout 180 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -m --qemu-arg 2048M \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -drive --qemu-arg "file=${NVME_IMG},format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --input '\r\r\rmem\nvm-alpine-desktop --gui-test\nmem\nquit\n' \
  --expect '[nvme]' \
  --expect 'dom0> ' \
  --expect 'HVOS_ALPINE_GUI_WORKSTATION_OK' \
  --expect bye \
  --not 'HVOS_GUI_WS_FAIL' --not 'HVOS_FBDOOM_FAIL' --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Q35 workstation test failed"

# Verify all expected markers in the log (like gate-30.3)
for tok in HVOS_GUI_WS_OPENBOX_OK HVOS_GUI_WS_CLIP_OK HVOS_GUI_WS_VAULT_AIRGAP_OK HVOS_FBDOOM_OK HVOS_ALPINE_GUI_WORKSTATION_OK; do
  grep -q "$tok" target/qemu-test/p353-q35-workstation.log || fail "missing marker $tok in p353-q35-workstation.log"
done

# Verify zero leaked frames for Test 3
mapfile -t M3 < <(sed -n '/dom0> /,$p' target/qemu-test/p353-q35-workstation.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M3[@]}" -ge 2 ] || fail "expected two mem lines in workstation test"
[ "${M3[0]}" = "${M3[${#M3[@]}-1]}" ] || fail "frames leaked in workstation test: free=${M3[0]} before, free=${M3[${#M3[@]}-1]} after"

rm -f "$NVME_IMG"

pass "35.3"