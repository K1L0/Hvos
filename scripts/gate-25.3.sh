#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo xtask live-gui --help >/dev/null || fail "cargo xtask live-gui --help failed"
cargo xtask live-gui --vnc --font-scale 2 --dry-run | grep -q 'vm-alpine-desktop --persist --font-scale 2' \
  || fail "cargo xtask live-gui --dry-run output unexpected"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p253 --kvm --timeout 340 \
  --input '\r\r\rmem\nvm-alpine-desktop --workstation-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_ALPINE_WORKSTATION_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "Alpine workstation test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p253.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "25.3"
