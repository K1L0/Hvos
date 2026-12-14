#!/usr/bin/env bash
# Card 41.0: TemplateVM & copy-on-write overlay hypercall ABI gate. A single KVM session runs
# `template-abi-test`, which binds a persistent CoW overlay to a [WORK] domain, rejects a duplicate
# persistent slice on a second [WORK] domain (-EBUSY) and a persistent slice on [DISP] (-EPERM),
# binds a volatile overlay on [DISP], bumps the CoW generation with ResetCow, and proves DomDestroy
# unbinds the template. Asserts HVOS_TEMPLATE_ABI_OK, zero leaked frames and zero TRACE_FAULT.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "host unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p410-template-abi --kvm --timeout 240 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\ntemplate-abi-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect HVOS_TEMPLATE_ABI_OK \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "TemplateVM & CoW overlay ABI test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p410-template-abi.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p410-template-abi.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "41.0"
