#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
build_iso --features dom0
cargo xtask test-qemu --image target/hvos.iso --name p54 --kvm --timeout 150 \
  --expect "[hvos] Phase 3 complete" \
  --expect "[hvos] dom0 module found (" \
  --expect "[hc] (d1) [dom0] online abi=1 hv=1" \
  --expect "[hc] (d1) [dom0] sysinfo cpus=" \
  --expect "[hc] (d1) [dom0] spawned dom2" \
  --expect "[hc] (d2) hello tick 0" \
  --expect "[hc] (d2) hello tick 2" \
  --expect "[hc] (d1) [dom0] destroyed dom2" \
  --expect "[hvos] dom0 shutdown" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "dom0 boot and child lifecycle"
pass "5.4"
