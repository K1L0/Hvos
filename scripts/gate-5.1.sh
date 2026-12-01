#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
build_iso --features selftest-cpl
cargo xtask test-qemu --image target/hvos.iso --name p51 --kvm --timeout 120 \
  --expect "[hvos] Phase 3 complete" \
  --expect "vec=13" \
  --expect "[hvos] cpl selftest ok" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "CPL!=0 #GP selftest"
pass "5.1"
