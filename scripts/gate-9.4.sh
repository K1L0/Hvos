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
cargo xtask test-qemu --image target/hvos.iso --name p94 --kvm --timeout 150 \
  --input '\r\r\rmem\npci-ls\nvirtio-test\nmem\nquit\n' \
  --expect "dom0> " \
  --expect "00:01.0 1af4:1003 virtio-console bar0=0xc000 irq=0x41" \
  --expect "00:02.0 1af4:1001 virtio-blk bar0=0xc040 irq=0x42" \
  --expect "virtio-blk ok: sector0=hvos-virtio-blk" \
  --expect "virtio-console tx: hello-from-virtio" \
  --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "PCI / VirtIO end-to-end gate"
LOG="target/qemu-test/p94.log"
FIRST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | head -n1)"
LAST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | tail -n1)"
[ -n "$FIRST_FREE" ] && [ "$FIRST_FREE" = "$LAST_FREE" ] || fail "frame leak across virtio-test lifecycle: $FIRST_FREE vs $LAST_FREE"
pass "9.4"
