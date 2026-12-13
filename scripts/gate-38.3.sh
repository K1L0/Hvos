#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p383-e2e --kvm --timeout 240 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nvm-create snap foo\nvm-save 2 snap1\nvm-kill 2\nvm-snapshots\nvm-restore snap1 WORK\nvm-kill 3\nsnapshot-abi-test\nvm-snapshot-test\nvm-migrate-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'vm-save: saved' \
  --expect 'vm-snapshots: 1 stored' \
  --expect 'vm-restore: restored' \
  --expect 'HVOS_SNAPSHOT_ABI_OK' \
  --expect 'HVOS_VM_SNAPSHOT_OK' \
  --expect 'HVOS_VM_MIGRATION_OK' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 38 end-to-end lifecycle failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p383-e2e.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p383-e2e.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "38.3"
