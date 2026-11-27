#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/hv-abi/tests/hv_abi.rs
H="$(sha256sum crates/hv-abi/tests/hv_abi.rs | cut -d' ' -f1)"
[ "$H" = "fab54c77b55da4dedc86a2982a10147c12d67564bd18545c024e52645ee0f8d7" ] || fail "crates/hv-abi/tests/hv_abi.rs was modified (it is fixed)"
grep -q '^hv-abi$' scripts/host-crates.txt || fail "add 'hv-abi' to scripts/host-crates.txt"
cargo test -p hv-abi 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hv-abi tests failed"
cargo build -p hv-abi --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hv-abi must build no_std"
pass "3.2"
