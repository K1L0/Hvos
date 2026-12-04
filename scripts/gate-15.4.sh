#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for d in GRAPHICS VIRTIO LINUX_GUEST ABI DOM0; do
  grep -qi "batch 15" "docs/${d}.md" 2>/dev/null || fail "docs/${d}.md has no Batch 15 update"
done
build_iso --dom0-shell
printf '%s\n' \
  "p142|--input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_VDA_OK --expect HVOS_BLK_RW_OK --expect HVOS_REAL_OK --expect bye" \
  "p143|--input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_BLK_RW_OK --expect HVOS_VSOCK_OK --expect HVOS_REAL_OK --expect bye" \
  "p144|--input '\r\r\rmem\nvm-app\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_APP_OK --expect bye" \
  "p151|--input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_GPU_PROBE_OK --expect HVOS_GPU_SCANOUT_OK --expect HVOS_REAL_OK --expect bye" \
  "p152|--input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_GPU_SCANOUT_OK --expect HVOS_INPUT_OK --expect HVOS_REAL_OK --expect bye" \
  "p153|--input '\r\r\rmem\nvm-gfx\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_GFX_DEMO_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 220 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 14-15 parallel regression failed"
pass "15.4"
