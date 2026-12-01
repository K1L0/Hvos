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
cargo xtask test-qemu --image target/hvos.iso --name p64 --kvm --timeout 150 \
  --input '\r\r\rsys-info\nvm-create hello w1\nvm-create spin s1\nvm-list\nvm-run 2\nvm-run 3\nvm-kill 2\nvm-kill 3\nmem\nquit\n' \
  --expect "dom0> " \
  --expect "abi=1 hv=1" \
  --expect "created domain 2 (w1)" \
  --expect "created domain 3 (s1)" \
  --expect "[hc] (d2) hello tick 2" \
  --expect "killed domain 2" \
  --expect "killed domain 3" \
  --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "dom0 shell lifecycle and preemption"
pass "6.4"
