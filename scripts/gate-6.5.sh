#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
grep -q "dom0-shell" docs/DOM0.md || fail "docs/DOM0.md must document 'dom0-shell'"
grep -q "EXIT_INTR" docs/ABI.md || fail "docs/ABI.md must document preemption / EXIT_INTR"
bash scripts/gate-all.sh 3. || fail "Batch 3 regression"
bash scripts/gate-all.sh 4. || fail "Batch 4 regression"
bash scripts/gate-all.sh 5. || fail "Batch 5 regression"
pass "6.5"
