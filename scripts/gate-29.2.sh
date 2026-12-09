#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p virtio-modern --quiet || fail "virtio-modern unit tests failed"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p292 --kvm --timeout 150 \
  --qemu-arg -netdev --qemu-arg "user,id=net0,net=192.168.76.0/24,dhcpstart=192.168.76.50,guestfwd=tcp:192.168.76.100:80-cmd:sh -c 'printf \"HTTP/1.0 200 OK\r\nContent-Length: 18\r\n\r\nHVOS_HOST_HTTP_OK\n\"'" \
  --qemu-arg -device --qemu-arg e1000e,netdev=net0 \
  --input '\r\r\rmem\nsys-net-dhcp-test\nmem\nquit\n' \
  --expect '[e1000e]' --expect 'dom0> ' --expect 'HVOS_SYSNET_DHCP_GUEST_OK' \
  --expect 'HVOS_SYSNET_DHCP_OK' --expect bye \
  --not 'HVOS_SYSNET_DHCP_GUEST_FAIL' --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "sys-net dynamic DHCP/real-LAN uplink test failed"
grep -q 'nameserver 192.168.76.3' target/qemu-test/p292.log || fail "missing dynamic DNS 192.168.76.3 in guest resolv.conf"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p292.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "29.2"
