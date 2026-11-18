#!/usr/bin/env bash
# usage: scripts/gate-all.sh [prefix]   e.g. "1." runs only gate-1.*.sh
set -uo pipefail
DIR="${GATE_DIR:-$(cd "$(dirname "$0")" && pwd)}"
PREFIX="${1:-}"
mapfile -t gates < <(ls "$DIR"/gate-"${PREFIX}"*.sh 2>/dev/null | grep -v 'gate-all.sh' | sort -V)
if [ "${#gates[@]}" -eq 0 ]; then echo "no gates found"; exit 0; fi
for g in "${gates[@]}"; do
  echo "== $(basename "$g")"
  if ! bash "$g"; then
    echo "FIRST FAILURE: $(basename "$g")" >&2
    exit 1
  fi
done
echo "ALL GATES PASSED (${#gates[@]})"
