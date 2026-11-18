#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
build_iso
cargo xtask test-qemu --image target/hvos.iso --name boot24 --timeout 60 \
  --expect "[svm] enabled" --expect "[svm] vmcb ready" \
  --not "KERNEL PANIC" --not "precheck failed" --not "[exc] #" || fail "vmcb setup"
pass "2.4"
