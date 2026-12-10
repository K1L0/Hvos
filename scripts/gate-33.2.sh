#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p332 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-snd-alsa-test\nmem\nquit\n' \
  --expect '[host-audio] ac97' --expect 'dom0> ' \
  --expect HVOS_VIRTIO_SND_ALSA_GUEST_OK --expect HVOS_VIRTIO_SND_ALSA_OK --expect bye \
  --not HVOS_VIRTIO_SND_ALSA_GUEST_FAIL --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "virtio-snd host audio + ALSA test failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p332.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "33.2"
