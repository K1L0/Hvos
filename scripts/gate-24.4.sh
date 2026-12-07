#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in ALPINE GUI_TERM STORAGE NET DOM0; do
  grep -qi "batch 24" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 24 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p233|--input '\r\r\rmem\nvm-term-desktop --hidpi-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_HIDPI_DESKTOP_OK --expect bye" \
  "p240|--input '\r\r\rmem\nvm-alpine-boot-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_ROOTFS_OK --expect bye" \
  "p241|--input '\r\r\rmem\nvm-alpine-dns-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_DNS_OK --expect bye" \
  "p242|--input '\r\r\rmem\nvm-alpine-apk-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_APK_OK --expect bye" \
  "p243|--input '\r\r\rmem\nvm-alpine-desktop --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_DESKTOP_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 340 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 23-24 parallel regression failed"
pass "24.4"
