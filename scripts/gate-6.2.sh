#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
cargo build -p dom0-rt --target x86_64-unknown-none --release 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "dom0-rt default build failed"
cargo build -p dom0-rt --target x86_64-unknown-none --release --features shell 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "dom0-rt --features shell build failed"
pass "6.2"
