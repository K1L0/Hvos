#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p151 --kvm --timeout 220 \
  --input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_GPU_PROBE_OK --expect HVOS_GPU_SCANOUT_OK --expect HVOS_REAL_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "virtio-gpu 2D scanout blit missing"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p151.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "15.1"
