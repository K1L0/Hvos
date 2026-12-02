#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

TMP_IMG="$(mktemp /tmp/hvos-custom-bzimage.XXXXXX)"
restore() {
  rm -f "$TMP_IMG"
  cargo xtask iso --force-synthetic >/dev/null 2>&1 || true
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT

# 1. Verify custom bzImage preservation across xtask iso runs
dd if=/dev/urandom of="$TMP_IMG" bs=1024 count=64 status=none
WANT_SHA="$(sha256sum "$TMP_IMG" | awk '{print $1}')"
cargo xtask iso --dom0-shell --linux-image "$TMP_IMG" 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask iso --linux-image failed"
GOT_SHA="$(sha256sum target/linux-guest/bzImage | awk '{print $1}')"
[ "$WANT_SHA" = "$GOT_SHA" ] || fail "custom bzImage was not copied ($WANT_SHA vs $GOT_SHA)"

cargo xtask iso --dom0-shell 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask iso without flags failed"
AFTER_SHA="$(sha256sum target/linux-guest/bzImage | awk '{print $1}')"
[ "$WANT_SHA" = "$AFTER_SHA" ] || fail "xtask iso overwrote custom bzImage"

# 2. Restore synthetic payload and verify 32 MiB dom0 + 64 MiB domU boot under KVM
cargo build -p hvos-kernel --target x86_64-unknown-none --release --features dom0 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvos-kernel --features dom0 build failed"
cargo xtask iso --dom0-shell --force-synthetic 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask iso --force-synthetic failed"

cargo xtask test-qemu --image target/hvos.iso --name p120 --kvm --timeout 120 \
  --input '\r\r\rmem\nvm-boot-linux\nmem\nquit\n' \
  --expect "dom0> " \
  --expect "[linux-ttyS0]" \
  --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "dom0 32 MiB / synthetic boot failed"

LOG="target/qemu-test/p120.log"
FIRST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | head -n1)"
LAST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | tail -n1)"
[ -n "$FIRST_FREE" ] && [ "$FIRST_FREE" = "$LAST_FREE" ] || fail "frame leak in 12.0: $FIRST_FREE vs $LAST_FREE"
pass "12.0"
