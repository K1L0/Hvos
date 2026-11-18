#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
pass()      { echo "PASS: $1"; }
fail()      { echo "FAIL: $1" >&2; exit 1; }
need_cmd()  { command -v "$1" >/dev/null 2>&1 || fail "missing command: $1"; }
need_file() { [ -f "$1" ] || fail "missing file: $1"; }

# build_iso [extra cargo features args...]: build kernel + ISO or fail
build_iso() {
  if ! cargo build -p hvos-kernel --target x86_64-unknown-none --release "$@" 2>&1 | tail -30; then fail "kernel build"; fi
  if ! cargo xtask iso 2>&1 | tail -3; then fail "iso build"; fi
}
