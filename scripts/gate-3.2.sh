#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/hv-abi/tests/hv_abi.rs
H="$(sha256sum crates/hv-abi/tests/hv_abi.rs | cut -d' ' -f1)"
[ "$H" = "59f8fb5d0c7ef0818d097a450ffdcd3601b2a9627b7d531b308051fd08ea2ed3" ] || fail "crates/hv-abi/tests/hv_abi.rs was modified (it is fixed)"
grep -q '^hv-abi$' scripts/host-crates.txt || fail "add 'hv-abi' to scripts/host-crates.txt"
cargo test -p hv-abi 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hv-abi tests failed"
cargo build -p hv-abi --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hv-abi must build no_std"
pass "3.2"
