#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
grep -q "0xFEC0_0000" docs/ACPI_IRQ.md || fail "docs/ACPI_IRQ.md must document IOAPIC MMIO"
grep -q "0x4000_0010" docs/ACPI_IRQ.md || fail "docs/ACPI_IRQ.md must document CPUID 0x4000_0010"
grep -q "vm-linux-real" docs/LINUX_GUEST.md || fail "docs/LINUX_GUEST.md must document vm-linux-real"
for g in scripts/gate-[3-9].[0-4].sh scripts/gate-10.[0-4].sh scripts/gate-11.[0-4].sh scripts/gate-12.[0-4].sh; do
  [ -f "$g" ] || continue
  bash "$g" || fail "regression failed: $g"
done
pass "12.5"
