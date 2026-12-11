#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p virtio-modern --quiet || fail "virtio-modern unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
debugfs -R "stat /usr/share/themes/CyberDruid/openbox-3/themerc" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing CyberDruid themerc"
debugfs -R "stat /root/.config/openbox/menu.xml" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing Openbox menu.xml"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p340 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-theme-hud-test\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
  --expect HVOS_CYBER_DRUID_THEME_OK --expect HVOS_REAL_XORG_SESSION_OK \
  --expect HVOS_CYBER_DRUID_HUD_OK --expect bye \
  --not HVOS_REAL_XORG_FAIL --not HVOS_XORG_OPENBOX_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Cyber-Druid compositor HUD & Openbox theme test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p340.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "34.0"
