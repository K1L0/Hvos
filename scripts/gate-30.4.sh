#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi -p virtio-modern -p xtask --quiet || fail "host unit tests failed"
build_iso --dom0-shell
mkdir -p target/qemu-test
truncate -s 280M target/qemu-test/nvme-29.3.img
truncate -s 280M target/qemu-test/nvme-30.3.img

run_one() {
  local p="$1"
  local common=(--image target/hvos.iso --name "$p" --kvm --timeout 340 --not "KERNEL PANIC" --not UNHANDLED --not "[exc] #")
  case "$p" in
    p290)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --input '\r\r\rmem\nsys-net-test\nsec-audit\nmem\nquit\n' \
        --expect 'dom0> ' --expect 'cap=0x40' --expect HVOS_HOST_HTTP_OK \
        --expect HVOS_SYSNET_OK --expect bye --not HVOS_UPLINK_HTTP_GUEST_FAIL
      ;;
    p291)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -netdev --qemu-arg user,id=net0 \
        --qemu-arg -device --qemu-arg e1000e,netdev=net0 \
        --input '\r\r\rmem\nhost-e1000e-probe\nmem\nquit\n' \
        --expect '[e1000e]' --expect 'dom0> ' --expect HVOS_HOST_E1000E_OK --expect bye
      ;;
    p292)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -netdev --qemu-arg "user,id=net0,net=192.168.76.0/24,dhcpstart=192.168.76.50,guestfwd=tcp:192.168.76.100:80-cmd:sh -c 'printf \"HTTP/1.0 200 OK\r\nContent-Length: 18\r\n\r\nHVOS_HOST_HTTP_OK\n\"'" \
        --qemu-arg -device --qemu-arg e1000e,netdev=net0 \
        --input '\r\r\rmem\nsys-net-dhcp-test\nmem\nquit\n' \
        --expect '[e1000e]' --expect 'dom0> ' --expect HVOS_SYSNET_DHCP_GUEST_OK \
        --expect HVOS_SYSNET_DHCP_OK --expect bye --not HVOS_SYSNET_DHCP_GUEST_FAIL
      ;;
    p293)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1024M \
        --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-29.3.img,format=raw,if=none,id=nvme0" \
        --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
        --qemu-arg -netdev --qemu-arg "user,id=net0,net=192.168.76.0/24,dhcpstart=192.168.76.50,guestfwd=tcp:192.168.76.100:80-cmd:sh -c 'printf \"HTTP/1.0 200 OK\r\nContent-Length: 18\r\n\r\nHVOS_HOST_HTTP_OK\n\"'" \
        --qemu-arg -device --qemu-arg e1000e,netdev=net0 \
        --input '\r\r\rmem\nvm-alpine-desktop --sysnet-test\nmem\nquit\n' \
        --expect '[e1000e]' --expect '[nvme]' --expect 'dom0> ' \
        --expect HVOS_SYSNET_RECOVERY_OK --expect bye --not HVOS_SYSNET_GUEST_FAIL
      ;;
    p300)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 2 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-gui-profile-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_GUI_MEM_OK --expect HVOS_VAULT_MEM_OK \
        --expect HVOS_GUI_PTR_OK --expect HVOS_GUI_PROFILE_OK --expect bye \
        --not HVOS_GUI_PROFILE_FAIL
      ;;
    p301)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-alpine-xorg-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_XORG_OPENBOX_OK --expect HVOS_XORG_TAB_OK --expect bye \
        --not HVOS_XORG_OPENBOX_FAIL
      ;;
    p302)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-doom-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_FBDOOM_OK --expect HVOS_FBDOOM_INPUT_OK \
        --expect HVOS_DOOM_TAB_OK --expect bye --not HVOS_FBDOOM_FAIL
      ;;
    p303)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-30.3.img,format=raw,if=none,id=nvme0" \
        --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
        --input '\r\r\rmem\nvm-alpine-desktop --gui-test\nmem\nquit\n' \
        --expect '[nvme]' --expect 'dom0> ' --expect HVOS_ALPINE_GUI_WORKSTATION_OK --expect bye \
        --not HVOS_GUI_WS_FAIL --not HVOS_FBDOOM_FAIL
      ;;
  esac
}
export -f run_one

printf '%s\n' p290 p291 p292 p293 p300 p301 p302 p303 \
  | xargs -d '\n' -P 3 -I {} bash -c 'run_one "$1"' _ {} \
  || fail "Batch 29-30 parallel regression failed"

grep -q 'nameserver 192.168.76.3' target/qemu-test/p292.log || fail "missing dynamic DNS 192.168.76.3 in p292.log"
for tok in HVOS_SYSNET_WORK_PRE_OK HVOS_SYSNET_VAULT_PRE_AIRGAP_OK HVOS_SYSNET_WORK_POST_OK HVOS_SYSNET_VAULT_POST_AIRGAP_OK; do
  grep -q "$tok" target/qemu-test/p293.log || fail "missing marker $tok in p293.log"
done
for tok in HVOS_GUI_WS_OPENBOX_OK HVOS_GUI_WS_CLIP_OK HVOS_GUI_WS_VAULT_AIRGAP_OK HVOS_FBDOOM_OK HVOS_FBDOOM_INPUT_OK; do
  grep -q "$tok" target/qemu-test/p303.log || fail "missing marker $tok in p303.log"
done
for p in p290 p291 p292 p293 p300 p301 p302 p303; do
  mapfile -t M < <(sed -n '/dom0> /,$p' "target/qemu-test/${p}.log" | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
  [ "${#M[@]}" -ge 2 ] || fail "${p}: expected two mem lines"
  [ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "${p}: frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
done
pass "30.4"
