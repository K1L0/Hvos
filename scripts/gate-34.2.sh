#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p virtio-modern --quiet || fail "virtio-modern unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"
build_iso --dom0-shell
NVME_IMG="target/qemu-test/p342-nvme.img"
mkdir -p target/qemu-test
rm -f "$NVME_IMG"
truncate -s 280M "$NVME_IMG"
cargo xtask test-qemu --image target/hvos.iso --name p342 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --qemu-arg -drive --qemu-arg "file=$NVME_IMG,if=none,id=nvme0,format=raw" \
  --qemu-arg -device --qemu-arg "nvme,drive=nvme0,serial=hvos342" \
  --input '\r\r\rmem\nvm-qol-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect '[sec-audit] seq=' --expect '[sec-audit] allow' \
  --expect HVOS_QOL_HOME_WRITE_OK --expect HVOS_QOL_HOME_PERSIST_OK \
  --expect HVOS_WORKSTATION_QOL_OK --expect bye \
  --not HVOS_QOL_HOME_PERSIST_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Workstation QOL test failed"
rm -f "$NVME_IMG"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p342.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "34.2"
