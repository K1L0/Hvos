#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
cargo test -p xtask 2>&1 | tail -15
cargo xtask test-qemu --selftest --name st1 --timeout 15 || fail "selftest should pass"
if cargo xtask test-qemu --selftest --name st2 --expect "NEVER-PRINTED" --timeout 5; then
  fail "missing expect string was not detected"
fi
if cargo xtask test-qemu --selftest --name st3 --not "SELFTEST-OK" --timeout 10; then
  fail "forbidden string was not detected"
fi
pgrep -f "qemu-system-x86_64.*qemu-test" >/dev/null && fail "orphan qemu left running"
pass "0.2"
