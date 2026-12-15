#!/usr/bin/env bash
# Card 44.1: unprivileged sys-usb isolated USB passthrough compartment gate.
# A single KVM q35 session runs:
#   - `usb-ls`: sys-usb enumerates the QEMU xHCI/USB test devices (FIDO2/U2F key 096e:0853,
#     USB mass-storage 46f4:0001, QEMU USB keyboard 0627:0003) with bus:dev, vid:pid, class
#     and description.
#   - `sys-usb-test`: usb-attach to a [DISP] domain is denied (-EPERM, `usb-deny` audited),
#     attach to [VAULT] succeeds, attach to a real [WORK] AppVM exposes the device inside the
#     guest (`HVOS_GUEST_USB_EXPOSED dev=1:2`), usb-detach revokes it cleanly, and
#     sys-usb-restart re-enumerates the devices with `mem: free=` before == after.
#   - CLI lifecycle: `tab-open work cli`, `usb-attach work 1:2`, `usb-detach 1:2`,
#     `tab-close 1`, `sys-usb-restart`, `vm-session-stop` (stops sys-usb), `sec-audit` decodes
#     the `usb-deny` / `usb-attach` / `usb-detach` records; `mem: free=` before == after and
#     zero `kind=7` (TRACE_FAULT) entries -> PASS: 44.1.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
build_iso --dom0-shell

cargo xtask test-qemu --image target/hvos.iso --name p441-usb --kvm --timeout 300 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1024M \
  --input '\r\r\rmem\nusb-ls\nsys-usb-test\nmem\ntab-open work cli\nusb-attach work 1:2\nusb-detach 1:2\ntab-close 1\nsys-usb-restart\nvm-session-stop\nsec-audit\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'usb-ls: 1:2 096e:0853 class=vendor FIDO2/U2F security key attached=sys-usb' \
  --expect 'usb-ls: 1:3 46f4:0001 class=mass-storage USB mass-storage attached=sys-usb' \
  --expect 'usb-ls: 1:4 0627:0003 class=HID QEMU USB keyboard attached=sys-usb' \
  --expect 'HVOS_GUEST_USB_EXPOSED dev=1:2' \
  --expect 'HVOS_USB_OK' \
  --expect 'usb-attach: 1:2 -> d' \
  --expect 'usb-detach: 1:2 revoked' \
  --expect 'sys-usb-restart: old=d' \
  --expect 'sec-audit: ' \
  --expect 'usb-deny dom=' \
  --expect bye \
  --not 'HVOS_USB_FAIL' --not 'HVOS_GUEST_USB_FAIL' \
  --not 'usb-attach: no live domain' --not 'error: sys-usb-test' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "sys-usb USB passthrough test failed"

LOG="target/qemu-test/p441-usb.log"

# sys-usb must enumerate the QEMU xHCI/USB test devices with the expected vid:pid/class.
grep -a -q 'usb-ls: 1:2 096e:0853 class=vendor FIDO2/U2F security key' "$LOG" \
  || fail "usb-ls did not enumerate the FIDO2/U2F security key"
grep -a -q 'usb-ls: 1:3 46f4:0001 class=mass-storage USB mass-storage' "$LOG" \
  || fail "usb-ls did not enumerate the USB mass-storage device"
grep -a -q 'usb-ls: 1:4 0627:0003 class=HID QEMU USB keyboard' "$LOG" \
  || fail "usb-ls did not enumerate the QEMU USB keyboard"

# [DISP] attachment must be denied and logged; [VAULT]/[WORK] attachments must succeed; the
# device must be exposed inside the real [WORK] AppVM (guest output), then revoked.
grep -a -q 'sys-usb-test: usb-attach to \[DISP\] d[0-9]* denied (-EPERM, audited)' "$LOG" \
  || fail "[DISP] usb-attach was not denied"
grep -a -q 'sys-usb-test: usb-attach to \[VAULT\] d[0-9]* exposed' "$LOG" \
  || fail "[VAULT] usb-attach did not succeed"
grep -a -q 'HVOS_GUEST_USB_EXPOSED dev=1:2 096e:0853 FIDO2/U2F security key' "$LOG" \
  || fail "USB device was not exposed inside the target [WORK] AppVM"
grep -a -q 'sys-usb-test: usb-detach revoked cleanly' "$LOG" \
  || fail "usb-detach did not revoke access"
grep -a -q 'usb-detach: 1:2 revoked from AppVM, returned to sys-usb' "$LOG" \
  || fail "usb-detach CLI did not revoke access"

# `sec-audit` must decode the USB audit events (`usb-deny`/`usb-attach`/`usb-detach`).
grep -a -q 'usb-deny dom=[0-9]* dev=1:2 zone=DISP kind=key' "$LOG" \
  || fail "sec-audit did not decode the [DISP] usb-deny record"
grep -a -q 'usb-attach dom=[0-9]* dev=1:2 zone=VAULT kind=key' "$LOG" \
  || fail "sec-audit did not decode the [VAULT] usb-attach record"
grep -a -q 'usb-attach dom=[0-9]* dev=1:2 zone=WORK kind=key' "$LOG" \
  || fail "sec-audit did not decode the [WORK] usb-attach record"
grep -a -q 'usb-detach dom=[0-9]* dev=1:2 zone=WORK kind=key' "$LOG" \
  || fail "sec-audit did not decode the usb-detach record"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "44.1"
