#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p xtask --quiet || fail "xtask unit tests failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
build_iso --dom0-shell
mkdir -p target/qemu-test
IMG="target/qemu-test/nvme-32.3.img"
truncate -s 280M "$IMG"
cargo xtask test-qemu --image target/hvos.iso --name p323 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --qemu-arg -drive --qemu-arg "file=${IMG},format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --input '\r\r\rmem\nvm-alpine-desktop --apps-test\nmem\nquit\n' \
  --expect '[nvme]' --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
  --expect HVOS_REAL_APPS_WORKSTATION_OK --expect bye \
  --not HVOS_REAL_XORG_FAIL --not HVOS_GUI_WS_FAIL --not HVOS_FBDOOM_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Real multi-app workstation test failed"
for tok in HVOS_REAL_XORG_SESSION_OK HVOS_GUI_WS_VAULT_AIRGAP_OK HVOS_REAL_DOOM_WAD_OK; do
  grep -q "$tok" target/qemu-test/p323.log || fail "missing marker $tok in p323.log"
done
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p323.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "32.3"
