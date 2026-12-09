#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p xtask --quiet || fail "xtask unit tests failed"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p291 --kvm --timeout 120 \
  --qemu-arg -netdev --qemu-arg user,id=net0 \
  --qemu-arg -device --qemu-arg e1000e,netdev=net0 \
  --input '\r\r\rmem\nhost-e1000e-probe\nmem\nquit\n' \
  --expect '[e1000e]' --expect 'backend=e1000e' --expect 'dom0> ' \
  --expect 'HVOS_HOST_E1000E_OK' --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "bare-metal e1000e probe failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p291.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "29.1"
