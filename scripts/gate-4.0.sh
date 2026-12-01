#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/hvsh/tests/hvsh.rs
H="$(sha256sum crates/hvsh/tests/hvsh.rs | cut -d' ' -f1)"
[ "$H" = "6db734ac8567fb2da78a2f9394c87206add39eee50d60aa7e7775f43e0914b29" ] || fail "crates/hvsh/tests/hvsh.rs was modified (it is fixed)"
grep -q '^hvsh$' scripts/host-crates.txt || fail "add 'hvsh' to scripts/host-crates.txt"
cargo test -p hvsh 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvsh tests failed"
cargo build -p hvsh --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvsh must build no_std"
pass "4.0"
