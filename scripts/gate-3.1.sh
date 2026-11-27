#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/gmem/tests/gmem.rs
H="$(sha256sum crates/gmem/tests/gmem.rs | cut -d' ' -f1)"
[ "$H" = "b33273c0f2532f40333064b6203f2028176294b4bff56c9f6a655b056b1ffb75" ] || fail "crates/gmem/tests/gmem.rs was modified (it is fixed)"
grep -q '^gmem$' scripts/host-crates.txt || fail "add 'gmem' to scripts/host-crates.txt"
cargo test -p gmem 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "gmem tests failed"
cargo build -p gmem --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "gmem must build no_std"
pass "3.1"
