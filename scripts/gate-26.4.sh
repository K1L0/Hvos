#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
mkdir -p target/qemu-test
truncate -s 32M target/qemu-test/nvme-26.2.img
truncate -s 280M target/qemu-test/nvme-26.3.img
printf '%s\n' \
  "p250|--input '\r\r\rmem\nvm-alpine-clock-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_CLOCK_OK --expect bye" \
  "p251|--input '\r\r\rmem\nvm-alpine-https-test\nmem\nquit\n' --expect 'dom0> ' --expect bye" \
  "p252|--input '\r\r\rmem\nvm-alpine-upstream-apk-test\nmem\nquit\n' --expect 'dom0> ' --expect bye" \
  "p253|--input '\r\r\rmem\nvm-alpine-desktop --workstation-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_WORKSTATION_OK --expect bye" \
  "p260|--qemu-arg -smp --qemu-arg 4 --input '\r\r\rmem\nsys-info\nsmp-probe\nmem\nquit\n' --expect 'dom0> ' --expect 'HVOS_SMP_OK online_cpus=4' --expect bye" \
  "p261|--qemu-arg -smp --qemu-arg 4 --input '\r\r\rmem\nvm-smp-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_VM_SMP_OK --expect bye" \
  "p262|--qemu-arg -drive --qemu-arg file=target/qemu-test/nvme-26.2.img,format=raw,if=none,id=nvme0 --qemu-arg -device --qemu-arg nvme,serial=hvos0,drive=nvme0 --input '\r\r\rmem\nhost-nvme-probe\nmem\nquit\n' --expect 'dom0> ' --expect 'HVOS_HOST_NVME_OK sectors=65536' --expect bye" \
  "p263|--qemu-arg -smp --qemu-arg 4 --qemu-arg -drive --qemu-arg file=target/qemu-test/nvme-26.3.img,format=raw,if=none,id=nvme0 --qemu-arg -device --qemu-arg nvme,serial=hvos0,drive=nvme0 --input '\r\r\rmem\nvm-alpine-desktop --smp-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_SMP_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 340 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 25-26 parallel regression failed"
grep -qE 'HVOS_ALPINE_HTTPS_OK|HVOS_ALPINE_HTTPS_SKIP_OFFLINE' target/qemu-test/p251.log \
  || fail "missing HVOS_ALPINE_HTTPS_OK / HVOS_ALPINE_HTTPS_SKIP_OFFLINE in p251.log"
grep -qE 'HVOS_ALPINE_UPSTREAM_APK_OK|HVOS_ALPINE_UPSTREAM_APK_OFFLINE_OK' target/qemu-test/p252.log \
  || fail "missing HVOS_ALPINE_UPSTREAM_APK_OK / HVOS_ALPINE_UPSTREAM_APK_OFFLINE_OK in p252.log"
for tok in HVOS_ALPINE_SMP_1A_OK HVOS_ALPINE_SMP_1B_OK HVOS_ALPINE_DESK_2A_OK HVOS_ALPINE_DESK_2B_OK; do
  grep -q "$tok" target/qemu-test/p263.log || fail "missing guest marker $tok in p263.log"
done
for p in p250 p251 p252 p253 p260 p261 p262 p263; do
  mapfile -t M < <(sed -n '/dom0> /,$p' "target/qemu-test/${p}.log" | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
  [ "${#M[@]}" -ge 2 ] || fail "${p}: expected two mem lines"
  [ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "${p}: frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
done
pass "26.4"
