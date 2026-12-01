#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
grep -q -- "--features dom0" docs/DOM0.md || fail "docs/DOM0.md must document '--features dom0'"
grep -q "dom0" docs/ABI.md || fail "docs/ABI.md must document the dom0 GPA layout"
bash scripts/gate-all.sh 3. || fail "Batch 3 regression"
bash scripts/gate-all.sh 4. || fail "Batch 4 regression"
pass "5.5"
