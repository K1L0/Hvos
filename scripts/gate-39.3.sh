#!/usr/bin/env bash
# Card 39.3: Batch 39 end-to-end integration gate. A single KVM session exercises the full
# `hvpkg` lifecycle — ABI registry smoke test, install/rollback, and offline-cache/sandbox
# promotion — and asserts the three HVOS markers, zero leaked frames, and zero TRACE_FAULT.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p xtask --quiet || fail "host unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p393-hvpkg-e2e --kvm --timeout 240 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\npkg-abi-test\nhvpkg-install-test\nhvpkg-sandbox-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect HVOS_PKG_ABI_OK \
  --expect HVOS_HVPKG_INSTALL_OK \
  --expect HVOS_HVPKG_SANDBOX_OK \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 39 hvpkg end-to-end lifecycle test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p393-hvpkg-e2e.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p393-hvpkg-e2e.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "39.3"
