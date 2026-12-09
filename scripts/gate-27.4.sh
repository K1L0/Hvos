#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
mkdir -p target/qemu-test
truncate -s 32M target/qemu-test/nvme-26.2.img
truncate -s 280M target/qemu-test/nvme-26.3.img
truncate -s 280M target/qemu-test/nvme-27.3.img
printf '%s\n' \
  "p260|--qemu-arg -smp --qemu-arg 4 --input '\r\r\rmem\nsys-info\nsmp-probe\nmem\nquit\n' --expect 'dom0> ' --expect 'HVOS_SMP_OK online_cpus=4' --expect bye" \
  "p261|--qemu-arg -smp --qemu-arg 4 --input '\r\r\rmem\nvm-smp-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_VM_SMP_OK --expect bye" \
  "p262|--qemu-arg -drive --qemu-arg file=target/qemu-test/nvme-26.2.img,format=raw,if=none,id=nvme0 --qemu-arg -device --qemu-arg nvme,serial=hvos0,drive=nvme0 --input '\r\r\rmem\nhost-nvme-probe\nmem\nquit\n' --expect 'dom0> ' --expect 'HVOS_HOST_NVME_OK sectors=65536' --expect bye" \
  "p263|--qemu-arg -smp --qemu-arg 4 --qemu-arg -drive --qemu-arg file=target/qemu-test/nvme-26.3.img,format=raw,if=none,id=nvme0 --qemu-arg -device --qemu-arg nvme,serial=hvos0,drive=nvme0 --input '\r\r\rmem\nvm-alpine-desktop --smp-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_SMP_OK --expect bye" \
  "p270|--input '\r\r\rmem\nsec-cap-test\nsec-audit\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_SEC_CAP_OK --expect 'sec-audit: 1 entries' --expect bye" \
  "p271|--input '\r\r\rmem\nvm-clipboard-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_CLIP_A_STAGED --expect HVOS_CLIP_B_RECEIVED --expect HVOS_CLIPBOARD_OK --expect bye" \
  "p272|--input '\r\r\rmem\nvm-qrexec-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_QREXEC_A_EXPORTED --expect HVOS_VMCOPY_OK --expect HVOS_QREXEC_B_VERIFIED --expect HVOS_QREXEC_OK --expect bye" \
  "p273|--qemu-arg -smp --qemu-arg 4 --qemu-arg -drive --qemu-arg file=target/qemu-test/nvme-27.3.img,format=raw,if=none,id=nvme0 --qemu-arg -device --qemu-arg nvme,serial=hvos0,drive=nvme0 --input '\r\r\rmem\nvm-alpine-desktop --qubes-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_QUBES_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 340 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 26-27 parallel regression failed"
for tok in HVOS_ALPINE_SMP_1A_OK HVOS_ALPINE_SMP_1B_OK HVOS_ALPINE_DESK_2A_OK HVOS_ALPINE_DESK_2B_OK; do
  grep -q "$tok" target/qemu-test/p263.log || fail "missing guest marker $tok in p263.log"
done
grep -q 'HVOS_CLIP_B_ISOLATED' target/qemu-test/p271.log || fail "missing HVOS_CLIP_B_ISOLATED in p271.log"
for tok in HVOS_QUBES_WORK_READY HVOS_QUBES_VAULT_AIRGAP_OK HVOS_QUBES_VAULT_VERIFIED HVOS_VMCOPY_OK; do
  grep -q "$tok" target/qemu-test/p273.log || fail "missing marker $tok in p273.log"
done
for p in p260 p261 p262 p263 p270 p271 p272 p273; do
  mapfile -t M < <(sed -n '/dom0> /,$p' "target/qemu-test/${p}.log" | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
  [ "${#M[@]}" -ge 2 ] || fail "${p}: expected two mem lines"
  [ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "${p}: frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
done
pass "27.4"
