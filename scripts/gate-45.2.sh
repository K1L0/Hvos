#!/usr/bin/env bash
# Card 45.2: Interactive `dom0` top-bar status badges & compartment controls.
# A single KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=debian`) runs `vm-topbar-test`
# followed by `sec-audit`, `hv-trace dump`, and `mem`:
#   1. Renders live `NET`/`FW`/`VPN`/`USB`/`CRYPT`/`SND` top-bar badges (`HVOS_TOPBAR_STATE_OK`).
#   2. Drives both hotkeys (`Ctrl+Shift+N/M/U/B`) and clickable top-bar hitboxes
#      (`hit_test_topbar`):
#      - `VPN` toggle (`vpn-up` -> `vpn-down`, audited `vpn-up`/`vpn-down`)
#      - `SND` mute toggle (`SND:MUTE` -> `SND:ON`)
#      - `USB` attach/deny policy (`[DISP*]` denied -> `usb-deny`, `[WORK]` attached -> `usb-attach`,
#        detached -> `usb-detach`)
#      - `debian-13` AppVM tab spawn (`Ctrl+Shift+B` -> boots `HVOS_DEBIAN_GLIBC_OK`)
#   3. Tears down cleanly with `HVOS_TOPBAR_CTRL_OK`, `mem: free=` before == after, and zero
#      `kind=7` (`TRACE_FAULT`) entries -> PASS: 45.2.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"

build_iso --dom0-shell

HVOS_GUI_TEMPLATE=debian cargo xtask test-qemu --image target/hvos.iso --name p452-e2e --kvm --timeout 600 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-topbar-test\nsec-audit\nhv-trace dump\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVOS_TOPBAR_STATE_OK ' \
  --expect 'HVOS_DEBIAN_GLIBC_OK ' \
  --expect 'HVOS_TOPBAR_CTRL_OK ' \
  --expect 'vpn-up dom=' \
  --expect 'vpn-down dom=' \
  --expect 'usb-deny dom=' \
  --expect 'usb-attach dom=' \
  --expect 'usb-detach dom=' \
  --expect 'HVOS_TRACE_OK ' \
  --expect 'bye' \
  --not 'vm-topbar-test:' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "interactive top-bar controls gate failed"

LOG="target/qemu-test/p452-e2e.log"

grep -a -q 'HVOS_TOPBAR_STATE_OK badges="NET:DN FW:OFF VPN:DN USB:OFF CRYPT:LOCK" snd=ON bar_px=[1-9][0-9]*' "$LOG" \
  || fail "initial top-bar badge state did not render as expected"
grep -a -q 'HVOS_TOPBAR_CTRL_OK vpn=up->down snd=mute->on usb=disp_deny,work_ok,detach_ok deb_tab=d[0-9]* tabs=3 audit=[1-9][0-9]* free=[0-9]*->[0-9]*' "$LOG" \
  || fail "vm-topbar-test did not report all interactive transitions"

mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "45.2"
