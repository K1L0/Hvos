#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file scripts/ci.sh
cargo fmt --all
bash scripts/ci.sh --no-gates || fail "ci.sh --no-gates"
grep -q '^xtask$' scripts/host-crates.txt || fail "host-crates.txt must list xtask"
pass "0.5"
