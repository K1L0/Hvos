#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso
cargo xtask test-qemu --image target/hvos.iso --name p35 --kvm --timeout 120 \
  --expect "[hvos] io stage ok" \
  --expect "(d1) hello tick 0" --expect "(d2) hello tick 0" \
  --expect "(d1) hello tick 1" --expect "(d2) hello tick 1" \
  --expect "(d1) hello tick 2" --expect "(d2) hello tick 2" \
  --expect "[hvos] scheduler: all domains finished" --expect "[hvos] sched stage ok" \
  --expect "[svm] p3 disabled (efer=0x" \
  --not "(d3)" --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "scheduler stage under KVM"
pass "3.5"
