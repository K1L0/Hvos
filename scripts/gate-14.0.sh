#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p140 --kvm --timeout 220 \
  --input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_VDA_OK --expect HVOS_REAL_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' --not 'No irq handler for vector' || fail "console/shutdown regression"
pass "14.0"
