#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in MICROVM_APP VIRTIO LINUX_GUEST ABI DOM0; do
  grep -qi "batch 14" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 14 update"
done
for p in 3. 10. 11. 12. 13. 14.; do
  bash scripts/gate-all.sh "$p" || fail "Batch ${p} regression"
done
pass "14.5"
