#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
IN='\r\r\rmem\nvm-linux-real\nmem\nquit\n'
cargo xtask test-qemu --image target/hvos.iso --name p133 --kvm --timeout 220 --input "$IN" \
  --expect 'dom0> ' --expect HVOS_VIRTIO_PROBE_OK --expect HVOS_VDA_OK --expect HVOS_REAL_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "vda mount marker missing"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p133.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines around vm-linux-real"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "13.3"
