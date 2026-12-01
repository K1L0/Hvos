#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
cargo test -p xtask 2>&1 | tail -8
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask tests failed"
build_iso --features selftest-echo
cargo xtask test-qemu --image target/hvos.iso --name e41 --timeout 90 \
  --input '\r\r\rhello world\rq\r' \
  --expect "[hvos] Phase 1 complete" --expect "[echo] hello world" --expect "[echo] q" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "serial input echo"
pass "4.1"
