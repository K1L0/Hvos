#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
printf '%s\n' \
  "p240|--input '\r\r\rmem\nvm-alpine-boot-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_ROOTFS_OK --expect bye" \
  "p241|--input '\r\r\rmem\nvm-alpine-dns-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_DNS_OK --expect bye" \
  "p242|--input '\r\r\rmem\nvm-alpine-apk-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_APK_OK --expect bye" \
  "p243|--input '\r\r\rmem\nvm-alpine-desktop --self-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_DESKTOP_OK --expect bye" \
  "p250|--input '\r\r\rmem\nvm-alpine-clock-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_CLOCK_OK --expect bye" \
  "p251|--input '\r\r\rmem\nvm-alpine-https-test\nmem\nquit\n' --expect 'dom0> ' --expect bye" \
  "p252|--input '\r\r\rmem\nvm-alpine-upstream-apk-test\nmem\nquit\n' --expect 'dom0> ' --expect bye" \
  "p253|--input '\r\r\rmem\nvm-alpine-desktop --workstation-test\nmem\nquit\n' --expect 'dom0> ' --expect HVOS_ALPINE_WORKSTATION_OK --expect bye" \
| xargs -d '\n' -P 3 -I {} bash -c '
  line="{}"
  name="${line%%|*}"
  args="${line#*|}"
  eval "./target/debug/xtask test-qemu --image target/hvos.iso --name $name --kvm --timeout 340 $args --not \"KERNEL PANIC\" --not UNHANDLED --not \"[exc] #\""
' || fail "Batch 24-25 parallel regression failed"
grep -qE 'HVOS_ALPINE_HTTPS_OK|HVOS_ALPINE_HTTPS_SKIP_OFFLINE' target/qemu-test/p251.log \
  || fail "missing HVOS_ALPINE_HTTPS_OK / HVOS_ALPINE_HTTPS_SKIP_OFFLINE in p251.log"
grep -qE 'HVOS_ALPINE_UPSTREAM_APK_OK|HVOS_ALPINE_UPSTREAM_APK_OFFLINE_OK' target/qemu-test/p252.log \
  || fail "missing HVOS_ALPINE_UPSTREAM_APK_OK / HVOS_ALPINE_UPSTREAM_APK_OFFLINE_OK in p252.log"
for p in p240 p241 p242 p243 p250 p251 p252 p253; do
  mapfile -t M < <(sed -n '/dom0> /,$p' "target/qemu-test/${p}.log" | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
  [ "${#M[@]}" -ge 2 ] || fail "${p}: expected two mem lines"
  [ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "${p}: frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
done
pass "25.4"
