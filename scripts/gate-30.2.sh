#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p virtio-modern -p xtask --quiet || fail "host unit tests failed"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p302 --kvm --timeout 150 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-doom-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_FBDOOM_OK --expect HVOS_FBDOOM_INPUT_OK \
  --expect HVOS_DOOM_TAB_OK --expect bye \
  --not HVOS_FBDOOM_FAIL --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "fbDOOM tab test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p302.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "30.2"
