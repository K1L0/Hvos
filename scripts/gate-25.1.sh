#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p251 --kvm --timeout 220 \
  --input '\r\r\rmem\nvm-alpine-https-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "Alpine WAN HTTPS test failed"
grep -qE 'HVOS_ALPINE_HTTPS_OK|HVOS_ALPINE_HTTPS_SKIP_OFFLINE' target/qemu-test/p251.log \
  || fail "missing HVOS_ALPINE_HTTPS_OK / HVOS_ALPINE_HTTPS_SKIP_OFFLINE in p251.log"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p251.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "25.1"
