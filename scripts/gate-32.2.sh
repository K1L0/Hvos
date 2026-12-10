#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p xtask --quiet || fail "xtask unit tests failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
debugfs -R "stat /usr/bin/fbdoom" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing /usr/bin/fbdoom"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p322 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-real-doom-test\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
  --expect HVOS_REAL_DOOM_WAD_OK --expect HVOS_REAL_DOOM_TAB_OK --expect bye \
  --not HVOS_FBDOOM_FAIL --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Real fbDOOM + freedoom1.wad test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p322.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "32.2"
