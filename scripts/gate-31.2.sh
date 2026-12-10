#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p vlapic -p hv-abi -p linux-boot --quiet || fail "host unit tests failed"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p312 --kvm --timeout 150 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-alpine-smp-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect 'HVOS_LINUX_SMP_OK nproc=2' --expect 'HVOS_ALPINE_SMP_TAB_OK' --expect bye \
  --not 'HVOS_LINUX_SMP_FAIL' --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "multi-vCPU Alpine Linux SMP test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p312.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "31.2"
