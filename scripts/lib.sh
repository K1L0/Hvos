#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
pass()      { echo "PASS: $1"; }
fail()      { echo "FAIL: $1" >&2; exit 1; }
need_cmd()  { command -v "$1" >/dev/null 2>&1 || fail "missing command: $1"; }
need_file() { [ -f "$1" ] || fail "missing file: $1"; }
