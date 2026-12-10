#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p331 --kvm --timeout 150 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nvm-snd-pcm-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect HVOS_VIRTIO_SND_PCM_GUEST_OK --expect HVOS_VIRTIO_SND_PCM_OK --expect bye \
  --not HVOS_VIRTIO_SND_PCM_GUEST_FAIL --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "virtio-snd PCM stream test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p331.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "33.1"
