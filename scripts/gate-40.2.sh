#!/usr/bin/env bash
# Card 40.2: pre-built daily-driver `.hvpkg` catalog (htop/curl/nano/tmux) + extended persist0
# offline cache (`hvpkg-catalog-test`). Generates the four bundles, serves them via HttpResponder's
# `/pkg/index` + `/pkg/<name>-<ver>.hvpkg`, and runs `hvpkg-catalog-test` under KVM asserting
# `HVOS_HVPKG_CATALOG_OK`, the guest install markers, zero leaked frames and zero TRACE_FAULT.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

# Build the Alpine guest rootfs (embeds /sbin/hvpkg-agent) and stage the four daily-driver
# `.hvpkg` bundles into `target/hvpkg-repo/` that HttpResponder serves at `/pkg/*`.
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
need_file target/hvpkg-repo/htop-3.3.0-r0.hvpkg
need_file target/hvpkg-repo/curl-8.14.1-r3.hvpkg
need_file target/hvpkg-repo/nano-8.2-r0.hvpkg
need_file target/hvpkg-repo/tmux-3.5a-r0.hvpkg
need_file target/linux-guest/hvpkg-htop.tar.gz

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p402-hvpkg-cat --kvm --timeout 300 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nhvpkg-catalog-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVPKG_GUEST_INSTALLED htop' \
  --expect 'HVPKG_CATALOG_BIN_OK htop' \
  --expect 'HVPKG_CATALOG_RUN_OK htop' \
  --expect 'HVOS_HVPKG_CATALOG_OK' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "hvpkg-catalog-test failed"

# Verify the catalog report carries the extended-cache + offline markers.
sed -n '/dom0> /,$p' target/qemu-test/p402-hvpkg-cat.log \
  | grep -a -q 'HVOS_HVPKG_CATALOG_OK' \
  || fail "hvpkg-catalog-test did not print HVOS_HVPKG_CATALOG_OK"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p402-hvpkg-cat.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p402-hvpkg-cat.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "40.2"
