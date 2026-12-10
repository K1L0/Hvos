#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
mkdir -p target/qemu-test
IMG="target/qemu-test/nvme-31.3.img"
truncate -s 280M "$IMG"
cargo xtask test-qemu --image target/hvos.iso --name p313 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --qemu-arg -drive --qemu-arg "file=${IMG},format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --input '\r\r\rmem\nvm-alpine-desktop --smp-test\nmem\nquit\n' \
  --expect '[nvme]' --expect 'dom0> ' --expect HVOS_GUI_SMP_WORKSTATION_OK --expect bye \
  --not HVOS_GUI_SMP_WS_FAIL --not HVOS_GUI_WS_FAIL --not HVOS_FBDOOM_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Multi-vCPU tabbed GUI workstation test failed"
for tok in HVOS_XORG_OPENBOX_OK HVOS_GUI_SMP_NPROC_OK HVOS_GUI_WS_VAULT_AIRGAP_OK HVOS_FBDOOM_OK HVOS_FBDOOM_INPUT_OK; do
  grep -q "$tok" target/qemu-test/p313.log || fail "missing marker $tok in p313.log"
done
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p313.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "31.3"
