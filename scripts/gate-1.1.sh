#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd readelf
if ! cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -30; then
  fail "kernel build"
fi
K=target/x86_64-unknown-none/release/hvos-kernel
need_file "$K"
readelf -h "$K" | grep -q "Entry point address:.*0xffffffff8" || fail "entry point not in higher half"
pass "1.1"
