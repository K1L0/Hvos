#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/mm/tests/contig.rs
H="$(sha256sum crates/mm/tests/contig.rs | cut -d' ' -f1)"
[ "$H" = "a2a859ab581f91eef060a756eaded73ce8b08983231faf23749574561709567b" ] || fail "crates/mm/tests/contig.rs was modified (it is fixed)"
cargo test -p mm 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "mm tests failed"
cargo build -p mm --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "mm must build no_std"
pass "2.2"
