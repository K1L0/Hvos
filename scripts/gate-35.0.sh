#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
need_cmd sgdisk
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

build_iso --dom0-shell
cargo xtask build-usb --skip-build || fail "cargo xtask build-usb failed"

USB_IMG="target/hvos-usb.img"
[ -s "$USB_IMG" ] || fail "missing or empty $USB_IMG"
sgdisk -v "$USB_IMG" >/dev/null || fail "sgdisk GPT verification failed on $USB_IMG"
GPT_INFO="$(sgdisk -p "$USB_IMG")"
echo "$GPT_INFO" | grep -q "EF00.*HVOS-ESP" || fail "missing EF00 HVOS-ESP partition in $USB_IMG"
echo "$GPT_INFO" | grep -q "EF02.*HVOS-BIOS-BOOT" || fail "missing EF02 HVOS-BIOS-BOOT partition in $USB_IMG"

# Verify FAT32 ESP contains \EFI\BOOT\BOOTX64.EFI, limine.conf (timeout: 2), and hvos-kernel.
python3 - "$USB_IMG" <<'PY' || fail "FAT32 ESP payload verification failed"
import sys
with open(sys.argv[1], "rb") as f:
    f.seek(2048 * 512)
    esp = f.read(64 * 1024 * 1024)
assert esp[82:90] == b"FAT32   ", "ESP is not FAT32"
assert esp[510:512] == b"\x55\xaa", "ESP missing boot signature"
assert b"BOOTX64 EFI" in esp, "BOOTX64.EFI directory entry missing in ESP"
assert b"timeout: 2\n" in esp, "limine.conf timeout: 2 missing in ESP"
assert b"boot():/boot/hvos-kernel" in esp, "hvos-kernel entry missing in limine.conf"
assert b"boot():/boot/dom0.elf" in esp, "dom0.elf module entry missing in limine.conf"
PY

mkdir -p target/qemu-test
NVME_IMG="target/qemu-test/p350-nvme-unformatted.img"
rm -f "$NVME_IMG"
truncate -s 32M "$NVME_IMG"

cargo xtask test-qemu --image target/hvos.iso --name p350 --kvm --timeout 60 \
  --qemu-arg -drive --qemu-arg "file=${NVME_IMG},format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=phys-ssd-0,drive=nvme0" \
  --input '\r\r\rmem\nvm-nvme-safeguard-test\nmem\nquit\n' \
  --expect '[nvme] safe-probe guard active' \
  --expect 'HVOS_NVME_SAFEGUARD_BLOCKED' \
  --expect 'HVOS_NVME_SAFEGUARD_OK' \
  --expect 'HVOS_NVME_SAFEGUARD_TEST_OK' \
  --expect 'dom0> ' --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "vm-nvme-safeguard-test failed"

# Confirm HVOSNVME signature was persisted to LBA 0 of the NVMe image.
python3 - "$NVME_IMG" <<'PY' || fail "HVOSNVME header missing on LBA 0 after format"
import sys
with open(sys.argv[1], "rb") as f:
    lba0 = f.read(512)
assert lba0[:8] == b"HVOSNVME", f"expected HVOSNVME at LBA 0, got {lba0[:8]!r}"
PY
rm -f "$NVME_IMG"

mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p350.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "35.0"
