#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p211 --kvm --timeout 280 \
  --input '\r\r\rmem\nvm-uplink-ping\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_UPLINK_PING_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "guest uplink ping via QEMU SLIRP failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p211.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "21.1"
