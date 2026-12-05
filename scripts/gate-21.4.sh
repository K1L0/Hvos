#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in UPLINK NET GUI_TERM VIRTIO ABI DOM0; do
  grep -qi "batch 21" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 21 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p201|--input '\r\r\rmem\nvm-net-ping\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_NET_DHCP_PING_OK --expect bye" \
  "p203|--input '\r\r\rmem\nvm-net-desktop --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_NET_INTERVM_OK --expect bye" \
  "p210|--input '\r\r\rmem\nhost-net-probe\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_UPLINK_NIC_OK --expect bye" \
  "p211|--input '\r\r\rmem\nvm-uplink-ping\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_UPLINK_PING_OK --expect bye" \
  "p212|--input '\r\r\rmem\nvm-uplink-http\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_UPLINK_HTTP_OK --expect bye" \
  "p213|--input '\r\r\rmem\nvm-net-desktop --uplink-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_UPLINK_DESKTOP_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 300 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 20-21 parallel regression failed"
pass "21.4"
