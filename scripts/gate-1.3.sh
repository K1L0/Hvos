#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
if ! cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -30; then
  fail "kernel build"
fi
if ! cargo xtask iso 2>&1 | tail -5; then fail "iso build"; fi
cargo xtask test-qemu --image target/hvos.iso --name boot13 --timeout 40 \
  --expect "[hvos] serial online" --expect "HHDM offset = 0x" --expect "USABLE" \
  --expect "[mm] usable total =" --not "KERNEL PANIC" || fail "hhdm/memmap output missing"
pass "1.3"
