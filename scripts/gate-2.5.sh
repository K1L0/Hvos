#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
build_iso
cargo xtask test-qemu --image target/hvos.iso --name boot25 --timeout 60 \
  --expect "[svm] vmcb ready" --expect "[svm] vmrun returned, exit=0x72" --expect "[hvos] first exit seen" \
  --not "KERNEL PANIC" --not "[exc] #" || fail "first vmrun/exit"
pass "2.5"
