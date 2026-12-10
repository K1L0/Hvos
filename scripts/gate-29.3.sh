#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
mkdir -p target/qemu-test
IMG="target/qemu-test/nvme-29.3.img"
truncate -s 280M "$IMG"
cargo xtask test-qemu --image target/hvos.iso --name p293 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1024M \
  --qemu-arg -drive --qemu-arg "file=${IMG},format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --qemu-arg -netdev --qemu-arg "user,id=net0,net=192.168.76.0/24,dhcpstart=192.168.76.50,guestfwd=tcp:192.168.76.100:80-cmd:sh -c 'printf \"HTTP/1.0 200 OK\r\nContent-Length: 18\r\n\r\nHVOS_HOST_HTTP_OK\n\"'" \
  --qemu-arg -device --qemu-arg e1000e,netdev=net0 \
  --input '\r\r\rmem\nvm-alpine-desktop --sysnet-test\nmem\nquit\n' \
  --expect '[e1000e]' --expect '[nvme]' --expect 'dom0> ' \
  --expect 'HVOS_SYSNET_RECOVERY_OK' --expect bye \
  --not 'HVOS_SYSNET_GUEST_FAIL' --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "sys-net hot-restart resilience test failed"
for tok in HVOS_SYSNET_WORK_PRE_OK HVOS_SYSNET_VAULT_PRE_AIRGAP_OK HVOS_SYSNET_WORK_POST_OK HVOS_SYSNET_VAULT_POST_AIRGAP_OK; do
  grep -q "$tok" target/qemu-test/p293.log || fail "missing marker $tok in p293.log"
done
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p293.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "29.3"
