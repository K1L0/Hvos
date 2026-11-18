#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/svm-defs/tests/layout.rs
H="$(sha256sum crates/svm-defs/tests/layout.rs | cut -d' ' -f1)"
[ "$H" = "bbaf54c1159754252ac735025cadb63962a517af63917c756587acef11c2ef81" ] || fail "crates/svm-defs/tests/layout.rs was modified (it is fixed)"
grep -q '^svm-defs$' scripts/host-crates.txt || fail "add 'svm-defs' to scripts/host-crates.txt"
cargo test -p svm-defs 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "svm-defs tests failed"
cargo build -p svm-defs --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "svm-defs must build no_std"
pass "2.1"
