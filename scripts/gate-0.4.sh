#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
printf '#!/bin/bash\nexit 0\n' > "$T/gate-0.1.sh"
printf '#!/bin/bash\nexit 1\n' > "$T/gate-0.2.sh"
printf '#!/bin/bash\ntouch "%s/ran03"\nexit 0\n' "$T" > "$T/gate-0.3.sh"
if GATE_DIR="$T" bash scripts/gate-all.sh >/dev/null 2>&1; then fail "should fail when a gate fails"; fi
[ ! -e "$T/ran03" ] || fail "did not stop at first failure"
printf '#!/bin/bash\nexit 0\n' > "$T/gate-0.2.sh"
GATE_DIR="$T" bash scripts/gate-all.sh >/dev/null 2>&1 || fail "should pass when all pass"
[ -e "$T/ran03" ] || fail "gate 0.3 never ran"
rm -f "$T"/gate-*.sh
printf '#!/bin/bash\necho 0.10 >> "%s/order"\n' "$T" > "$T/gate-0.10.sh"
printf '#!/bin/bash\necho 0.9 >> "%s/order"\n'  "$T" > "$T/gate-0.9.sh"
GATE_DIR="$T" bash scripts/gate-all.sh >/dev/null 2>&1 || fail "ordering run failed"
[ "$(tr '\n' ' ' < "$T/order")" = "0.9 0.10 " ] || fail "wrong gate order"
pass "0.4"
