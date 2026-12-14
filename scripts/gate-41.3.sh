#!/usr/bin/env bash
# Card 41.3: Batch 41 end-to-end integration gate. A single KVM session exercises the full
# TemplateVM copy-on-write overlay lifecycle — `template-abi-test` (Hc::DomTemplateOp ABI) ->
# `vm-cow-overlay-test` (guest overlayfs root + per-zone persistent /home) -> `vm-template-test`
# (`dom0> vm-template` list/clone/reset-cow) — asserting HVOS_TEMPLATE_ABI_OK, HVOS_COW_OVERLAY_OK
# and HVOS_VM_TEMPLATE_OK, mem: free= before == after, and zero TRACE_FAULT -> PASS: 41.3.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p xtask --quiet || fail "host unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p413-template-e2e --kvm --timeout 500 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\ntemplate-abi-test\nvm-cow-overlay-test\nvm-template-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect HVOS_TEMPLATE_ABI_OK \
  --expect HVOS_COW_MOUNT_OK \
  --expect HVOS_COW_WRITE_OK \
  --expect HVOS_COW_VOLATILE_OK \
  --expect HVOS_COW_PERSIST_OK \
  --expect HVOS_COW_OVERLAY_OK \
  --expect HVOS_COW_TPL_WRITE_OK \
  --expect HVOS_COW_TPL_RESET_OK \
  --expect HVOS_VM_TEMPLATE_OK \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 41 TemplateVM CoW overlay end-to-end lifecycle test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p413-template-e2e.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p413-template-e2e.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "41.3"
