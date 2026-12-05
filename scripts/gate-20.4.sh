#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in NET GUI_TERM COMPOSITOR VIRTIO ABI DOM0; do
  grep -qi "batch 20" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 20 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p190|--input '\r\r\rmem\nvm-blk-rootfs-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_BLK_ROOTFS_OK --expect bye" \
  "p193|--input '\r\r\rmem\nvm-term-desktop --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_TERM_DESKTOP_OK --expect bye" \
  "p200|--input '\r\r\rmem\nvm-net-probe\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_NET_PROBE_OK --expect bye" \
  "p201|--input '\r\r\rmem\nvm-net-ping\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_NET_DHCP_PING_OK --expect bye" \
  "p202|--input '\r\r\rmem\nvm-net-http\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_NET_TCP_HTTP_OK --expect bye" \
  "p203|--input '\r\r\rmem\nvm-net-desktop --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_NET_INTERVM_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 300 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 19-20 parallel regression failed"
pass "20.4"
