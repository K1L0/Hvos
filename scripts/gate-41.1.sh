#!/usr/bin/env bash
# Card 41.1: TemplateVM copy-on-write overlay + per-zone persistent /home gate. A single KVM
# session runs `vm-cow-overlay-test`, which boots [WORK] bound to CowPersist (writes
# /home/work-secret.txt + /etc/cow-marker into the persist0 CoW + /home slices), boots [DISP] bound
# to CowVolatile (tmpfs overlay, zero persist0 writeback), and respawns [WORK] on the same slices to
# verify both markers survived. Asserts HVOS_COW_OVERLAY_OK, mem: free= before == after, and zero
# TRACE_FAULT entries. The guest-side markers (HVOS_COW_WRITE_OK / HVOS_COW_VOLATILE_OK /
# HVOS_COW_PERSIST_OK) are emitted on ttyS0 and asserted here too.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "host unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p411-cow-overlay --kvm --timeout 300 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nvm-cow-overlay-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect HVOS_COW_MOUNT_OK \
  --expect HVOS_COW_WRITE_OK \
  --expect HVOS_COW_VOLATILE_OK \
  --expect HVOS_COW_PERSIST_OK \
  --expect HVOS_COW_OVERLAY_OK \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "CoW overlay / persistent home test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p411-cow-overlay.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p411-cow-overlay.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "41.1"
