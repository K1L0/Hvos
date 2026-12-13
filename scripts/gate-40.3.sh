#!/usr/bin/env bash
# Card 40.3: Batch 40 end-to-end integration gate. A single KVM session exercises the full
# `.hvpkg` application-bundle lifecycle — multi-chunk pack/stream, real Alpine guest-agent delivery,
# and the pre-built daily-driver catalog + offline persist0 cache — asserting all three HVOS markers,
# zero leaked frames, and zero TRACE_FAULT -> PASS: 40.3.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p xtask --quiet || fail "host unit tests failed"

# Stage the four daily-driver `.hvpkg` bundles so `hvpkg-catalog-test` can discover them in-ROM.
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p403-hvpkg-e2e --kvm --timeout 400 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nhvpkg-pack-test\nhvpkg-real-app-test\nhvpkg-catalog-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect HVOS_HVPKG_PACK_OK \
  --expect 'HVPKG_GUEST_INSTALLED hvpkg-probe' \
  --expect 'HVPKG_PROBE_EXEC_OK' \
  --expect HVOS_HVPKG_REAL_APP_OK \
  --expect 'HVPKG_GUEST_INSTALLED htop' \
  --expect 'HVPKG_CATALOG_BIN_OK htop' \
  --expect 'HVPKG_CATALOG_RUN_OK htop' \
  --expect HVOS_HVPKG_CATALOG_OK \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 40 hvpkg end-to-end lifecycle test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p403-hvpkg-e2e.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p403-hvpkg-e2e.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "40.3"
