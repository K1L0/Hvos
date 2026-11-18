#!/usr/bin/env bash
# usage: scripts/ci.sh [--no-gates]
source "$(dirname "$0")/lib.sh"
cargo fmt --all -- --check || fail "formatting (run: cargo fmt --all)"
while read -r pkg; do
  [ -z "$pkg" ] && continue
  echo "== cargo test -p $pkg"
  cargo test -p "$pkg" 2>&1 | tail -15
  [ "${PIPESTATUS[0]}" -eq 0 ] || fail "tests failed in $pkg"
done < scripts/host-crates.txt
if [ "${1:-}" != "--no-gates" ]; then
  bash scripts/gate-all.sh || fail "gate-all"
fi
pass "ci"
