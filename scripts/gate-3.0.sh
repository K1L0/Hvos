#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/npt/tests/npt.rs
H="$(sha256sum crates/npt/tests/npt.rs | cut -d' ' -f1)"
[ "$H" = "87522baa8eed866492be053a61983447da84bf4250f0e2a2134205020c549a10" ] || fail "crates/npt/tests/npt.rs was modified (it is fixed)"
grep -q '^npt$' scripts/host-crates.txt || fail "add 'npt' to scripts/host-crates.txt"
cargo test -p npt 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "npt tests failed"
cargo build -p npt --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "npt must build no_std"
pass "3.0"
