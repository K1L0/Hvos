#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in DESKTOP COMPOSITOR VIRTIO ABI DOM0; do
  grep -qi "batch 17" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 17 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p160|--input '\r\r\rmem\nwin-layout tile\nvm-gfx\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_COMP_VIEWPORT_OK --expect HVOS_GFX_DEMO_OK --expect bye" \
  "p163|--input '\r\r\rmem\nvm-app-gui\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_COMP_APP_GUI_OK --expect bye" \
  "p170|--input '\r\r\rmem\nvm-ptr-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_INPUT_PTR_OK --expect bye" \
  "p171|--input '\r\r\rmem\nvm-hid-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_HOST_HID_OK --expect bye" \
  "p172|--input '\r\r\rmem\nwin-bar\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_DESKTOP_BAR_OK --expect bye" \
  "p173|--input '\r\r\rmem\nvm-desktop\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_DESKTOP_LIVE_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 280 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 16-17 parallel regression failed"
pass "17.4"
