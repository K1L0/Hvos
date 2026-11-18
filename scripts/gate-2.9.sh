#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso
cargo xtask test-qemu --image target/hvos.iso --name kvm29 --kvm --timeout 120 \
  --expect "npt=true" --expect "[svm] exit CPUID leaf=0x40000000" --expect "[svm] exit VMMCALL nr=1" \
  --expect "[svm] exit HLT" --expect "[hvos] Phase 2 complete" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "Phase 2 under KVM"
pass "2.9"
