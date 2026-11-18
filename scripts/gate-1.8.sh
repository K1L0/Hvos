#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
if ! cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -30; then fail "kernel build"; fi
if ! cargo xtask iso 2>&1 | tail -3; then fail "iso build"; fi
cargo xtask test-qemu --image target/hvos.iso --name boot18 --timeout 40 \
  --expect "[cpu] vendor: " --expect "[cpu] features: vmx=" \
  --expect "[acpi] rsdp at 0x" --expect "[acpi] table APIC" \
  --not "KERNEL PANIC" || fail "cpu/acpi report"
pass "1.8"
