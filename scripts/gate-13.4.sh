#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
# Scripted regression ONLY. vm-linux-live's interactive path is human-verified (see docs/LINUX_IRQ_VIRTIO.md)
# and cannot be driven by --input, which has no notion of a human reacting to a live prompt.
cargo xtask test-qemu --image target/hvos.iso --name p134 --kvm --timeout 220 \
  --input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_VDA_OK --expect HVOS_REAL_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "scripted regression after adding vm-linux-live"
grep -q "vm-linux-live" crates/dom0-rt/src/shell.rs || fail "vm-linux-live command not found in shell.rs"
pass "13.4"
