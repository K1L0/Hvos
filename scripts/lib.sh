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
  if [ "${1:-}" = "--dom0-shell" ]; then
    shift
    if ! cargo build -p hvos-kernel --target x86_64-unknown-none --release --features dom0 "$@" 2>&1 | tail -30; then fail "kernel build"; fi
    if ! cargo xtask iso --dom0-shell 2>&1 | tail -15; then fail "iso build"; fi
    return 0
  fi
  if ! cargo build -p hvos-kernel --target x86_64-unknown-none --release "$@" 2>&1 | tail -30; then fail "kernel build"; fi
  if ! cargo xtask iso 2>&1 | tail -3; then fail "iso build"; fi
}

# expect_after_prompt <logfile> <string>...
# Ordered substring check on the part of the log AFTER the first shell prompt ("hvos> ").
# Independent of how test-qemu orders its own --expect checks.
expect_after_prompt() {
  local f="$1"; shift
  [ -f "$f" ] || fail "missing log $f"
  local text
  text="$(sed -n '/hvos> /,$p' "$f")"
  [ -n "$text" ] || fail "no shell prompt found in $f"
  local s
  for s in "$@"; do
    case "$text" in
      *"$s"*) ;;
      *) fail "not found (in order) after the prompt: $s" ;;
    esac
    text="${text#*"$s"}"
  done
}
