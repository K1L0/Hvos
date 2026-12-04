#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in LIVE_DESKTOP DESKTOP COMPOSITOR VIRTIO ABI DOM0; do
  grep -qi "batch 18" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 18 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p170|--input '\r\r\rmem\nvm-ptr-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_INPUT_PTR_OK --expect bye" \
  "p173|--input '\r\r\rmem\nvm-desktop\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_DESKTOP_LIVE_OK --expect bye" \
  "p180|--input '\r\r\rmem\nvm-keymap-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_KEYMAP_FULL_OK --expect bye" \
  "p181|--input '\r\r\rmem\nwin-cursor-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_CURSOR_SPRITE_OK --expect bye" \
  "p182|--input '\r\r\rmem\nvm-desktop-live --ticks 40\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_DESKTOP_LOOP_OK --expect bye" \
  "p183|--input '\r\r\rmem\nvm-desktop-live --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_DESKTOP_E2E_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 280 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 17-18 parallel regression failed"
pass "18.4"
