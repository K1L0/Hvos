#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in DISPLAY_HIDPI GUI_TERM COMPOSITOR VIRTIO ABI DOM0; do
  grep -qi "batch 23" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 23 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p193|--input '\r\r\rmem\nvm-term-desktop --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_TERM_DESKTOP_OK --expect bye" \
  "p223|--input '\r\r\rmem\nvm-term-desktop --persist-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_PERSIST_DESKTOP_OK --expect bye" \
  "p230|--input '\r\r\rmem\nvm-scanout-resize-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_SCANOUT_RESIZE_OK --expect bye" \
  "p231|--input '\r\r\rmem\nvm-fbterm-hidpi-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_FBTERM_HIDPI_OK --expect bye" \
  "p232|--input '\r\r\rmem\ndesktop-layout-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_DESKTOP_1080P_OK --expect bye" \
  "p233|--input '\r\r\rmem\nvm-term-desktop --hidpi-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_HIDPI_DESKTOP_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 300 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 19-23 parallel regression failed"
pass "23.4"
