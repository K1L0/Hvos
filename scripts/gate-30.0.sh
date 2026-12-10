#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p virtio-modern -p xtask --quiet || fail "host unit tests failed"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p300 --kvm --timeout 150 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-gui-profile-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_GUI_MEM_OK --expect HVOS_VAULT_MEM_OK \
  --expect HVOS_GUI_PTR_OK --expect HVOS_GUI_PROFILE_OK --expect bye \
  --not HVOS_GUI_PROFILE_FAIL --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "GUI tab profile test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p300.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "30.0"
