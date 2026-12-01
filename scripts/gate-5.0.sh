#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/elf64/tests/elf64.rs
H="$(sha256sum crates/elf64/tests/elf64.rs | cut -d' ' -f1)"
[ "$H" = "83efe105934cb1fb53ed54444097a0468eed9b57f1a4b9b88bc2b7e41fb57f95" ] || fail "crates/elf64/tests/elf64.rs was modified (it is fixed)"
grep -q '^elf64$' scripts/host-crates.txt || fail "add 'elf64' to scripts/host-crates.txt"
cargo test -p elf64 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "elf64 tests failed"
cargo build -p elf64 --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "elf64 must build no_std"
pass "5.0"
