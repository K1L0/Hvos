#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p272 --kvm --timeout 120 \
  --input '\r\r\rmem\nvm-qrexec-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect 'HVOS_QREXEC_A_EXPORTED' --expect 'HVOS_VMCOPY_OK' \
  --expect 'HVOS_QREXEC_B_VERIFIED' --expect 'HVOS_QREXEC_OK' --expect bye \
  --not 'HVOS_QREXEC_GUEST_FAIL' --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "qrexec / vm-copy test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p272.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "27.2"
