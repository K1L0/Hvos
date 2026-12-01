#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
cargo build -p hvos-kernel --target x86_64-unknown-none --release --features dom0 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvos-kernel --features dom0 build failed"
cargo xtask iso --dom0-shell 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask iso --dom0-shell failed"
cargo xtask test-qemu --image target/hvos.iso --name p74 --kvm --timeout 150 \
  --input '\r\r\rmem\nvm-create echo-svc s1\nvm-create echo-svc s2\nchan-ping 2 alpha\nchan-ping 3 beta\nvm-kill 2\nvm-kill 3\nmem\nquit\n' \
  --expect "chan-ping reply: echo: alpha" \
  --expect "chan-ping reply: echo: beta" \
  --expect "killed domain 2" \
  --expect "killed domain 3" \
  --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "multi-domain grant lifecycle and cleanup"
LOG="target/qemu-test/p74.log"
FIRST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | head -n1)"
LAST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | tail -n1)"
[ -n "$FIRST_FREE" ] && [ "$FIRST_FREE" = "$LAST_FREE" ] || fail "frame leak across grant lifecycle: $FIRST_FREE vs $LAST_FREE"
pass "7.4"
