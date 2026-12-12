#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p362-torture --kvm --timeout 600 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 2048M \
  --input '\r\r\rmem\nvm-torture-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVOS_TORTURE_STRESS_OK' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "vm-torture-test failed"

# Check for zero TRACE_FAULT entries in trace dump
TRACE_FAULT_COUNT=$(grep -c 'kind=7' target/qemu-test/p362-torture.log || true)
[ "$TRACE_FAULT_COUNT" -eq 0 ] || fail "found $TRACE_FAULT_COUNT TRACE_FAULT entries in trace dump"

# Check for zero leaked frames
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p362-torture.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

pass "36.2"
