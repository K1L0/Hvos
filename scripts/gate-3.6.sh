#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso
cargo xtask test-qemu --image target/hvos.iso --name p36 --kvm --timeout 120 \
  --expect "[hvos] Phase 2 complete" --expect "[hvos] npt stage ok" --expect "[hvos] io stage ok" \
  --expect "[hvos] sched stage ok" --expect "[svm] p3 disabled (efer=0x" --expect "[hvos] Phase 3 complete" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "full Phase 3 under KVM"
EFER="$(grep -o '\[svm\] p3 disabled (efer=0x[0-9a-f]*' target/qemu-test/p36.log | head -1 | sed 's/.*0x//')"
[ -n "$EFER" ] || fail "no efer value in log"
[ $(( (0x$EFER >> 12) & 1 )) -eq 0 ] || fail "EFER.SVME still set after Phase 3"
cargo xtask test-qemu --image target/hvos.iso --name p36tcg --timeout 60 \
  --expect "[hvos] Phase 2 complete" --expect "[npt] unsupported, skipping Phase 3" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "plain QEMU run"
bash scripts/gate-all.sh 1. || fail "Batch 1 regression"
bash scripts/gate-all.sh 2. || fail "Batch 2 regression"
pass "3.6"
