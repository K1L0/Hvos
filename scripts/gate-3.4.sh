#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso
cargo xtask test-qemu --image target/hvos.iso --name p34 --kvm --timeout 120 \
  --expect "[hvos] npt stage ok" \
  --expect "[io] out port=0xe9 size=1 val=0x48" --expect "[io] out port=0xe9 size=1 val=0x69" \
  --expect "[io] in port=0x1234 size=1 -> 0xff" --expect "[hc] report 0xff" \
  --expect "[msr] read 0x1b -> 0xfee00900" --expect "[hc] report 0xfee00900" \
  --expect "[msr] write 0x1b = 0xfee00800" --expect "[hvos] io stage ok" \
  --expect "[svm] p3 disabled (efer=0x" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "io/msr stage under KVM"
pass "3.4"
