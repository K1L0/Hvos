#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
mkdir -p target/qemu-test
IMG="target/qemu-test/nvme-27.3.img"
truncate -s 280M "$IMG"
cargo xtask test-qemu --image target/hvos.iso --name p273 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -drive --qemu-arg "file=${IMG},format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --input '\r\r\rmem\nvm-alpine-desktop --qubes-test\nmem\nquit\n' \
  --expect 'dom0> ' --expect 'HVOS_ALPINE_QUBES_OK' --expect bye \
  --not 'HVOS_QUBES_GUEST_FAIL' --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "Zero-trust Qubes workstation test failed"
for tok in HVOS_QUBES_WORK_READY HVOS_QUBES_VAULT_AIRGAP_OK HVOS_QUBES_VAULT_VERIFIED HVOS_VMCOPY_OK; do
  grep -q "$tok" target/qemu-test/p273.log || fail "missing marker $tok in p273.log"
done
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p273.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "27.3"
