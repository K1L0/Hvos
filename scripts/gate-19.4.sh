#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in GUI_TERM LIVE_DESKTOP DESKTOP COMPOSITOR VIRTIO DOM0; do
  grep -qi "batch 19" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 19 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p180|--input '\r\r\rmem\nvm-keymap-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_KEYMAP_FULL_OK --expect bye" \
  "p183|--input '\r\r\rmem\nvm-desktop-live --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_DESKTOP_E2E_OK --expect bye" \
  "p190|--input '\r\r\rmem\nvm-blk-rootfs-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_BLK_ROOTFS_OK --expect bye" \
  "p191|--input '\r\r\rmem\nvm-fbterm-render-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_FBTERM_RENDER_OK --expect bye" \
  "p192|--input '\r\r\rmem\nvm-fbterm-shell-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_FBTERM_SHELL_OK --expect bye" \
  "p193|--input '\r\r\rmem\nvm-term-desktop --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_TERM_DESKTOP_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 300 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 18-19 parallel regression failed"
pass "19.4"
