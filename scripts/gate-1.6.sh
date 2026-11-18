#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/mm/tests/frame_alloc.rs
H="$(sha256sum crates/mm/tests/frame_alloc.rs | cut -d' ' -f1)"
[ "$H" = "48e59c79e0ef256341754f8a8782bc66f556f7c1c8c827a27e019e7ece3b92d8" ] || fail "crates/mm/tests/frame_alloc.rs was modified (it is fixed)"
grep -q '^mm$' scripts/host-crates.txt || fail "add 'mm' to scripts/host-crates.txt"
cargo test -p mm 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "mm tests failed"
cargo build -p mm --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "mm must build no_std for x86_64-unknown-none"
pass "1.6"
