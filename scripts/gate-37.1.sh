#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p371-hotkey --kvm --timeout 180 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nclipboard status\nclipboard wipe\nvm-clipboard-hotkey-test\nclipboard status\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVOS_CLIPBOARD_HOTKEY_OK' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "clipboard hotkey test failed"

# Verify zero leaked frames
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p371-hotkey.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries
FAULT_COUNT=$(grep -c 'TRACE_FAULT' target/qemu-test/p371-hotkey.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "37.1"
