#!/usr/bin/env bash
# Card 40.1: guest /sbin/hvpkg-agent unpack + offline apk installer, and hvpkg real-app delivery.
# Boots [DISP] and [WORK] Alpine guests running /sbin/hvpkg-agent, delivers the hvpkg-probe
# .tar.gz bundle over the chunked vsock diode inbox, verifies the binary executes inside both,
# confirms [VAULT] promotion is rejected, and asserts zero leaked frames + zero TRACE_FAULT.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p xtask --quiet || fail "host unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p401-hvpkg-reapp --kvm --timeout 240 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nhvpkg-real-app-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVPKG_GUEST_INSTALLED hvpkg-probe' \
  --expect 'HVPKG_PROBE_EXEC_OK' \
  --expect 'HVOS_HVPKG_REAL_APP_OK' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "hvpkg-real-app-test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p401-hvpkg-reapp.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p401-hvpkg-reapp.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "40.1"
