#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
build_iso
cargo xtask test-qemu --image target/hvos.iso --name boot23 --timeout 60 \
  --expect "[hvos] Phase 1 complete" --expect "[svm] probe: nrips=" --expect "[svm] enabled (efer=0x" \
  --not "KERNEL PANIC" --not "[exc] #" || fail "svm enable"
pass "2.3"
