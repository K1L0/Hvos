#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT

cargo xtask build-linux-guest 2>&1 | tail -30
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask build-linux-guest failed"
[ -s target/linux-guest/bzImage-real ] || fail "missing target/linux-guest/bzImage-real"
[ -s target/linux-guest/initramfs-real.cpio.gz ] || fail "missing target/linux-guest/initramfs-real.cpio.gz"

cargo build -p hvos-kernel --target x86_64-unknown-none --release --features dom0 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvos-kernel --features dom0 build failed"
cargo xtask iso --dom0-shell 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask iso --dom0-shell failed"

cargo xtask test-qemu --image target/hvos.iso --name p124 --kvm --timeout 180 \
  --input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' \
  --expect "dom0> " \
  --expect "HVOS_REAL_LINUX_READY" \
  --expect "HVOS_REAL_OK" \
  --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "real upstream Linux guest gate failed"

LOG="target/qemu-test/p124.log"
FIRST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | head -n1)"
LAST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | tail -n1)"
[ -n "$FIRST_FREE" ] && [ "$FIRST_FREE" = "$LAST_FREE" ] || fail "frame leak in 12.4: $FIRST_FREE vs $LAST_FREE"
pass "12.4"
