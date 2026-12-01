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
cargo xtask test-qemu --image target/hvos.iso --name p73 --kvm --timeout 150 \
  --input '\r\r\rvm-create echo-svc svc1\nchan-ping 2 hello-ipc\nvm-kill 2\nquit\n' \
  --expect "dom0> " \
  --expect "created domain 2 (svc1)" \
  --expect "chan-ping reply: echo: hello-ipc" \
  --expect "killed domain 2" \
  --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "chan-ping round-trip IPC"
pass "7.3"
