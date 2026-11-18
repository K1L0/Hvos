#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
build_iso
cargo xtask test-qemu --image target/hvos.iso --name boot26 --timeout 60 \
  --expect "[svm] exit CPUID leaf=0x40000000" --expect "[svm] exit VMMCALL nr=1" \
  --expect "[svm] exit HLT" --expect "[hvos] guest halted cleanly" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "nr=2989" --not "[exc] #" || fail "exit loop"
pass "2.6"
