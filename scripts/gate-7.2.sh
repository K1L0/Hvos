#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
grep -qx "hvchan" scripts/host-crates.txt || fail "hvchan must be listed in scripts/host-crates.txt"
cargo test -p hvchan 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvchan unit tests failed"
pass "7.2"
