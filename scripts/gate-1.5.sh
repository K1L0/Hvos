#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
run_case() {
  local feat="$1" name="$2"; shift 2
  local args=()
  for e in "$@"; do args+=(--expect "$e"); done
  if ! cargo build -p hvos-kernel --target x86_64-unknown-none --release --features "$feat" 2>&1 | tail -30; then
    fail "kernel build with $feat"
  fi
  if ! cargo xtask iso 2>&1 | tail -3; then fail "iso with $feat"; fi
  cargo xtask test-qemu --image target/hvos.iso --name "$name" --timeout 40 "${args[@]}" \
    --not "KERNEL PANIC" || fail "selftest $feat"
}
run_case selftest-ud st15ud "[exc] #UD"
run_case selftest-df st15df "[exc] #DF" "[exc] #DF on IST stack"
pass "1.5"
