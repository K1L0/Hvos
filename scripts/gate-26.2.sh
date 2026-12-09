#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
mkdir -p target/qemu-test
IMG="target/qemu-test/nvme-26.2.img"
truncate -s 32M "$IMG"
cargo xtask test-qemu --image target/hvos.iso --name p262 --kvm --timeout 60 \
  --qemu-arg -drive --qemu-arg "file=${IMG},format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --input '\r\r\rmem\nhost-nvme-probe\nmem\nquit\n' \
  --expect 'dom0> ' --expect 'HVOS_HOST_NVME_OK sectors=65536' --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "NVMe controller probe failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p262.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "26.2"
