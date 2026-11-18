#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for c in git make gcc xorriso; do need_cmd "$c"; done
mkdir -p target/fake && head -c 4096 /dev/zero > target/fake/hvos-kernel
cargo xtask iso --kernel target/fake/hvos-kernel 2>&1 | tail -5
need_file target/hvos.iso
[ "$(stat -c %s target/hvos.iso)" -gt 100000 ] || fail "iso suspiciously small"
listing="$(xorriso -indev target/hvos.iso -find / -type f 2>/dev/null)"
for p in /boot/hvos-kernel /boot/limine/limine.conf /boot/limine/limine-bios.sys /EFI/BOOT/BOOTX64.EFI; do
  echo "$listing" | grep -q "$p" || fail "iso missing $p"
done
pass "0.3"
