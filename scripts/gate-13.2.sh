#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p132 --kvm --timeout 200 \
  --input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_REAL_LINUX_READY --expect HVOS_VIRTIO_PROBE_OK --expect HVOS_REAL_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "virtio-pci probe marker missing"
pass "13.2"
