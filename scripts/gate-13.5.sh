#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in ACPI_IRQ VIRTIO LINUX_GUEST ABI LINUX_IRQ_VIRTIO; do
  grep -qi "batch 13" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 13 update"
done
bash scripts/gate-all.sh 3. || fail "Batch 3 regression"
bash scripts/gate-all.sh 1[0-2]\\. || fail "Batch 10-12 regression"
pass "13.5"
