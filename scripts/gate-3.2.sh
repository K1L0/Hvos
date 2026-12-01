#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/hv-abi/tests/hv_abi.rs
H="$(sha256sum crates/hv-abi/tests/hv_abi.rs | cut -d' ' -f1)"
[ "$H" = "b492ca753705ec4d080ea8ee1b9bc2f34c8f8d2aa393317a3875589c3d1fccb7" ] || fail "crates/hv-abi/tests/hv_abi.rs was modified (it is fixed)"
grep -q '^hv-abi$' scripts/host-crates.txt || fail "add 'hv-abi' to scripts/host-crates.txt"
cargo test -p hv-abi 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hv-abi tests failed"
cargo build -p hv-abi --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hv-abi must build no_std"
pass "3.2"
