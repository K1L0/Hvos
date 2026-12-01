#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
grep -q "DomConsoleInput" docs/ABI.md || fail "docs/ABI.md must document DomConsoleInput"
grep -q "0xFEE0_0000" docs/LINUX_GUEST.md || fail "docs/LINUX_GUEST.md must document vLAPIC MMIO"
for g in scripts/gate-[3-9].[0-4].sh scripts/gate-10.[0-4].sh scripts/gate-11.[0-4].sh; do
  [ -f "$g" ] || continue
  bash "$g" || fail "regression failed: $g"
done
pass "11.5"
