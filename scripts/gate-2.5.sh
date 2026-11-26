#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
build_iso
cargo xtask test-qemu --image target/hvos.iso --name boot25 --timeout 60 \
  --expect "[svm] vmcb ready" --expect "[svm] exit CPUID leaf=0x40000000" \
  --not "KERNEL PANIC" --not "[exc] #" || fail "first vmrun/exit"
pass "2.5"
