#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi -p virtio-modern -p xtask --quiet || fail "host unit tests failed"
build_iso --dom0-shell
mkdir -p target/qemu-test
truncate -s 280M target/qemu-test/nvme-27.3.img
truncate -s 280M target/qemu-test/nvme-28.3.img
printf '%s\n' \
  "p270|--input '\r\r\rmem\nsec-cap-test\nsec-audit\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_SEC_CAP_OK --expect 'sec-audit: 1 entries' --expect bye" \
  "p271|--input '\r\r\rmem\nvm-clipboard-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_CLIP_A_STAGED --expect HVOS_CLIP_B_RECEIVED --expect HVOS_CLIPBOARD_OK --expect bye" \
  "p272|--input '\r\r\rmem\nvm-qrexec-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_QREXEC_A_EXPORTED --expect HVOS_VMCOPY_OK --expect HVOS_QREXEC_B_VERIFIED --expect HVOS_QREXEC_OK --expect bye" \
  "p273|--qemu-arg -smp --qemu-arg 4 --qemu-arg -drive --qemu-arg file=target/qemu-test/nvme-27.3.img,format=raw,if=none,id=nvme0 --qemu-arg -device --qemu-arg nvme,serial=hvos0,drive=nvme0 --input '\r\r\rmem\nvm-alpine-desktop --qubes-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_QUBES_OK --expect bye" \
  "p280|--input '\r\r\rmem\nvm-tabs-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_TABS_OK --expect bye" \
  "p281|--input '\r\r\rmem\nvm-tab-lifecycle-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_TAB_LIFECYCLE_OK --expect bye" \
  "p282|--input '\r\r\rmem\nvm-dispvm-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_DISP1_SECRET --expect HVOS_DISP2_CLEAN --expect HVOS_DISPVM_OK --expect bye --not HVOS_DISP_LEAK" \
  "p283|--qemu-arg -smp --qemu-arg 4 --qemu-arg -drive --qemu-arg file=target/qemu-test/nvme-28.3.img,format=raw,if=none,id=nvme0 --qemu-arg -device --qemu-arg nvme,serial=hvos0,drive=nvme0 --input '\r\r\rmem\nvm-alpine-desktop --tabs-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_TABS_OK --expect bye --not HVOS_TABS_GUEST_FAIL" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 340 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 27-28 parallel regression failed"
grep -q 'HVOS_CLIP_B_ISOLATED' target/qemu-test/p271.log || fail "missing HVOS_CLIP_B_ISOLATED in p271.log"
for tok in HVOS_QUBES_WORK_READY HVOS_QUBES_VAULT_AIRGAP_OK HVOS_QUBES_VAULT_VERIFIED HVOS_VMCOPY_OK; do
  grep -q "$tok" target/qemu-test/p273.log || fail "missing marker $tok in p273.log"
done
for tok in HVOS_TABS_WORK_READY HVOS_TABS_VAULT_AIRGAP_OK HVOS_OPEN_IN_DISPVM_OK HVOS_TABS_DISP_VERIFIED; do
  grep -q "$tok" target/qemu-test/p283.log || fail "missing marker $tok in p283.log"
done
for p in p270 p271 p272 p273 p280 p281 p282 p283; do
  mapfile -t M < <(sed -n '/dom0> /,$p' "target/qemu-test/${p}.log" | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
  [ "${#M[@]}" -ge 2 ] || fail "${p}: expected two mem lines"
  [ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "${p}: frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
done
pass "28.4"
