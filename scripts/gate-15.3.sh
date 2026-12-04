#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p153 --kvm --timeout 240 \
  --input '\r\r\rmem\nvm-gfx\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_GFX_DEMO_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "vm-gfx graphical demo marker missing"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p153.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines around vm-gfx"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "15.3"
