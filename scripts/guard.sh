#!/usr/bin/env bash
# Fixed guard (do not edit). usage: scripts/guard.sh [--clean]
source "$(dirname "$0")/lib.sh"
BASE=handoff-baseline
git rev-parse -q --verify "refs/tags/$BASE" >/dev/null || fail "missing tag $BASE"
PROT="scripts :^scripts/host-crates.txt crates/mm/tests crates/svm-defs/tests crates/kernel/linker.ld crates/kernel/build.rs AGENTS.md crates/npt/tests crates/gmem/tests crates/hv-abi/tests crates/kernel/src/payloads.rs crates/hvsh/tests crates/elf64/tests crates/ioapic/tests"
if ! git diff --quiet "$BASE" -- $PROT; then
  git diff --stat "$BASE" -- $PROT
  fail "protected files changed since $BASE"
fi
[ -z "$(git ls-files --others --exclude-standard -- scripts :^scripts/host-crates.txt crates/mm/tests crates/svm-defs/tests crates/npt/tests crates/gmem/tests crates/hv-abi/tests crates/hvsh/tests crates/elf64/tests)" ] \
  || fail "untracked files in protected directories"
if [ "${1:-}" = "--clean" ]; then
  [ -z "$(git status --short)" ] || { git status --short; fail "working tree not clean (commit your work)"; }
  ! pgrep -f "qemu-system-x86_64" >/dev/null || fail "stray qemu process running"
fi
pass "guard"
