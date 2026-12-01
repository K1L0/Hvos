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
cargo xtask test-qemu --image target/hvos.iso --name p84 --kvm --timeout 150 \
  --input '\r\r\rmem\ncpuid\nvm-create irq-echo isvc\nirq-ping 2 hello-virq\nvm-kill 2\nmem\nquit\n' \
  --expect "dom0> " \
  --expect "cpuid: leaf=0x40000000 sig=HvosHvosHvos max=0x40000001" \
  --expect "irq-ping reply: irq-echo: hello-virq" \
  --expect "killed domain 2" \
  --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "vIRQ / CPUID / irq-ping gate"
LOG="target/qemu-test/p84.log"
FIRST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | head -n1)"
LAST_FREE="$(grep -o 'mem: free=[0-9]*' "$LOG" | tail -n1)"
[ -n "$FIRST_FREE" ] && [ "$FIRST_FREE" = "$LAST_FREE" ] || fail "frame leak across vIRQ lifecycle: $FIRST_FREE vs $LAST_FREE"
pass "8.4"
