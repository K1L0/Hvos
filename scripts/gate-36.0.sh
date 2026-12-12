#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p360-hv-trace --kvm --timeout 180 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nvm-smp-test\nvm-snd-pcm-test\nhv-trace stats\nhv-trace dump\nhv-trace clear\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVOS_VM_SMP_OK' \
  --expect 'HVOS_VIRTIO_SND_PCM_OK' \
  --expect 'HVOS_TRACE_OK' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "hv-trace flight recorder test failed"

TRACE_COUNT=$(grep -c 'HVOS_TRACE_OK' target/qemu-test/p360-hv-trace.log)
[ "$TRACE_COUNT" -ge 3 ] || fail "expected at least 3 HVOS_TRACE_OK markers, found $TRACE_COUNT"

mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p360-hv-trace.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

pass "36.0"
