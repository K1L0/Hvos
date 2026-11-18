#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
build_iso --features selftest-svm-ud
cargo xtask test-qemu --image target/hvos.iso --name st27ud --timeout 60 \
  --expect "[svm] guest exception vec=6" --expect "[hvos] guest died (expected in selftest)" \
  --not "KERNEL PANIC" || fail "guest #UD case"
build_iso --features selftest-svm-badvmcb
cargo xtask test-qemu --image target/hvos.iso --name st27bad --kvm --timeout 90 \
  --expect "VMEXIT_INVALID" --expect "[hvos] guest died (expected in selftest)" \
  --not "KERNEL PANIC" || fail "bad VMCB case (KVM)"
pass "2.7"
