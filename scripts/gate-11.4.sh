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
cargo xtask test-qemu --image target/hvos.iso --name p114 --kvm --timeout 150 \
  --input '\r\r\rmem\nvm-linux-sh\nmem\nquit\n' \
  --expect "dom0> " \
  --expect "[linux-ttyS0] (d2) vlapic: 3 ticks ok" \
  --expect "[linux-ttyS0] (d2) Linux hvos 6.12.0-hvos x86_64" \
  --expect "[linux-ttyS0] (d2) System halted." \
  --expect "linux shell exited cleanly" \
  --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "interactive Linux shell gate"
LOG="target/qemu-test/p114.log"
FIRST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | head -n1)"
LAST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | tail -n1)"
[ -n "$FIRST_FREE" ] && [ "$FIRST_FREE" = "$LAST_FREE" ] || fail "frame leak across Linux shell lifecycle: $FIRST_FREE vs $LAST_FREE"
pass "11.4"
