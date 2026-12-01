#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
cargo test -p virtio-defs 2>&1 | tail -20
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "virtio-defs unit tests failed"
cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "hvos-kernel build failed"
pass "9.1"
