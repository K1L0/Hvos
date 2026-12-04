#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in COMPOSITOR GRAPHICS VIRTIO ABI DOM0; do
  grep -qi "batch 16" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 16 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p151|--input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_GPU_PROBE_OK --expect HVOS_GPU_SCANOUT_OK --expect HVOS_REAL_OK --expect bye" \
  "p153|--input '\r\r\rmem\nvm-gfx\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_GFX_DEMO_OK --expect bye" \
  "p160|--input '\r\r\rmem\nwin-layout tile\nvm-gfx\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_COMP_VIEWPORT_OK --expect HVOS_GFX_DEMO_OK --expect bye" \
  "p161|--input '\r\r\rmem\nvm-gfx-dual\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_COMP_MULTI_OK --expect bye" \
  "p162|--input '\r\r\rmem\nvm-focus-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_COMP_FOCUS_OK --expect bye" \
  "p163|--input '\r\r\rmem\nvm-app-gui\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_COMP_APP_GUI_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 260 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 15-16 parallel regression failed"
pass "16.4"
