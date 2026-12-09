#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p271 --kvm --timeout 120 \
  --input '\r\r\rmem\nvm-clipboard-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect 'HVOS_CLIP_A_STAGED' --expect 'HVOS_CLIP_B_RECEIVED' \
  --expect 'HVOS_CLIPBOARD_OK' --expect bye \
  --not 'HVOS_CLIP_GUEST_FAIL' --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "dom0 secure clipboard test failed"
grep -q 'HVOS_CLIP_B_ISOLATED' target/qemu-test/p271.log || fail "missing HVOS_CLIP_B_ISOLATED in p271.log"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p271.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "27.1"
