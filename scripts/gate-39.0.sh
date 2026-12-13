#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p390-pkg-abi --kvm --timeout 180 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\npkg-abi-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVOS_PKG_ABI_OK' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "hvpkg ABI smoke test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p390-pkg-abi.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -c 'TRACE_FAULT' target/qemu-test/p390-pkg-abi.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

# `[GUI]` openbox boot path auto-brings up lo/eth0 (DHCP lease) without manual shell setup:
# assert the shipped ISO's guest init carries the bringup + lease probe (runtime observation of
# `HVOS_GUI_NET_OK ip=10.0.2.15` requires dom0's live uplink pump, see docs/RUN_LOG.md 39.0).
grep -a -q 'ip link set eth0 up' target/hvos.iso || fail "guest init lost the eth0 bringup"
grep -a -q 'HVOS_GUI_NET_OK ip=10.0.2.15' target/hvos.iso || fail "guest init lost the DHCP lease probe"

pass "39.0"
