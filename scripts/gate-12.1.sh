#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
cargo test --bin hvos-kernel --target x86_64-unknown-linux-gnu cpuid 2>&1 | tail -25
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "kernel cpuid/pit host tests failed"
cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvos-kernel build failed"
pass "12.1"
