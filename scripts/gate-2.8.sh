#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
build_iso
cargo xtask test-qemu --image target/hvos.iso --name boot28 --timeout 60 \
  --expect "[hvos] guest halted cleanly" --expect "[svm] disabled (efer=0x" --expect "[hvos] Phase 2 complete" \
  --not "KERNEL PANIC" --not "[exc] #" || fail "teardown"
LOG=target/qemu-test/boot28.log
EFER="$(grep -o '\[svm\] disabled (efer=0x[0-9a-f]*' "$LOG" | sed 's/.*0x//')"
[ -n "$EFER" ] || fail "no efer value in log"
[ $(( (0x$EFER >> 12) & 1 )) -eq 0 ] || fail "EFER.SVME still set after disable"
pass "2.8"
