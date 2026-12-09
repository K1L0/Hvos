#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi -p virtio-modern --quiet || fail "host unit tests failed"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p282 --kvm --timeout 180 \
  --input '\r\r\rmem\nvm-dispvm-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect 'HVOS_DISP1_SECRET' --expect 'HVOS_DISP2_CLEAN' \
  --expect 'HVOS_DISPVM_OK' --expect bye \
  --not 'HVOS_DISP_LEAK' --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "dom0 disposable VM test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p282.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "28.2"
