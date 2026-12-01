#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
cargo build -p hvos-kernel --target x86_64-unknown-none --release --features dom0 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvos-kernel --features dom0 build failed"
cargo xtask iso --dom0-shell 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask iso --dom0-shell failed"
cargo xtask test-qemu --image target/hvos.iso --name p63 --kvm --timeout 120 \
  --input '\r\r\rhelp\nquit\n' \
  --expect "dom0> " \
  --expect "vm-create" \
  --expect "bye" \
  --expect "[hvos] dom0 shutdown" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "dom0 shell boot and quit"
pass "6.3"
