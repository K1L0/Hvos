#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p252 --kvm --timeout 300 \
  --input '\r\r\rmem\nvm-alpine-upstream-apk-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "Alpine upstream apk persistence test failed"
grep -qE 'HVOS_ALPINE_UPSTREAM_APK_OK|HVOS_ALPINE_UPSTREAM_APK_OFFLINE_OK' target/qemu-test/p252.log \
  || fail "missing HVOS_ALPINE_UPSTREAM_APK_OK / HVOS_ALPINE_UPSTREAM_APK_OFFLINE_OK in p252.log"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p252.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "25.2"
