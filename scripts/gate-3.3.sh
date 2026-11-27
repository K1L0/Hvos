#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso
cargo xtask test-qemu --image target/hvos.iso --name p33tcg --timeout 60 \
  --expect "[hvos] Phase 2 complete" --expect "[npt] unsupported, skipping Phase 3" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "plain QEMU must skip Phase 3 cleanly"
cargo xtask test-qemu --image target/hvos.iso --name p33 --kvm --timeout 120 \
  --expect "[hvos] Phase 2 complete" --expect "[npt] guest ram mapped (1024 KiB)" \
  --expect "[npf] gpa=0x10000000 present=false write=false fetch=false" \
  --expect "[hvos] npt stage ok" --expect "[svm] p3 disabled (efer=0x" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "npt stage under KVM"
pass "3.3"
