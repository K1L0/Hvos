#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
grep -q "GrantOffer" docs/ABI.md || fail "docs/ABI.md must document GrantOffer"
grep -q "hvchan" docs/CHAN.md || fail "docs/CHAN.md must document hvchan"
bash scripts/gate-all.sh 3. || fail "Batch 3 regression"
bash scripts/gate-all.sh 4. || fail "Batch 4 regression"
bash scripts/gate-all.sh 5. || fail "Batch 5 regression"
bash scripts/gate-all.sh 6. || fail "Batch 6 regression"
pass "7.5"
