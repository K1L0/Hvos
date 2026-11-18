#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
if grep -n '+vmx' xtask/src/qemu.rs; then fail "xtask/src/qemu.rs still mentions +vmx"; fi
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm (kvm group + wsl --shutdown)"
build_iso
cargo xtask test-qemu --image target/hvos.iso --name tcg20 --timeout 60 \
  --expect "svm=true" --not "KERNEL PANIC" || fail "TCG boot"
cargo xtask test-qemu --image target/hvos.iso --name kvm20 --kvm --timeout 90 \
  --expect "npt=true" --not "KERNEL PANIC" || fail "KVM boot (expect npt=true)"
pass "2.0"
