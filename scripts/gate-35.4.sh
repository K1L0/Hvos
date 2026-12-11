#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib.sh
cargo test -p hv-abi --quiet || fail "hv-abi failed"
cargo test -p xtask --quiet || fail "xtask failed"
bash scripts/gate-35.0.sh
bash scripts/gate-35.1.sh
bash scripts/gate-35.2.sh
bash scripts/gate-35.3.sh
bash scripts/gate-34.3.sh
echo "PASS: gate-35.4 (Batch 35 complete, zero leaked frames)"
