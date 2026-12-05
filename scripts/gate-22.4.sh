#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in STORAGE GUI_TERM VIRTIO ABI DOM0; do
  grep -qi "batch 22" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 22 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p190|--input '\r\r\rmem\nvm-blk-rootfs-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_BLK_ROOTFS_OK --expect bye" \
  "p213|--input '\r\r\rmem\nvm-net-desktop --uplink-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_UPLINK_DESKTOP_OK --expect bye" \
  "p220|--input '\r\r\rmem\nvm-blk-write-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_BLK_WRITE_OK --expect bye" \
  "p221|--input '\r\r\rmem\nvm-blk-persist-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_BLK_PERSIST_OK --expect bye" \
  "p222|--input '\r\r\rmem\nhost-blk-sync-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_HOST_BLK_SYNC_OK --expect bye" \
  "p223|--input '\r\r\rmem\nvm-term-desktop --persist-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_PERSIST_DESKTOP_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 320 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 19-22 parallel regression failed"
pass "22.4"
