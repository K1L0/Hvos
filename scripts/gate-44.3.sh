#!/usr/bin/env bash
# Card 44.3: Batch 44 end-to-end integration gate (`v3.5.0`). A single KVM q35 `-smp 4 -m 1536M`
# session with `HVOS_GUI_TEMPLATE=debian` (read-only `gui0` carries `trixie-rootfs.ext4`) and
# `HVOS_SLIRP_EXT=1` combines every Batch 44 capability in one boot:
#   1. `debian-13` (`glibc`) template: `vm-template list` reports `debian-13(id=4,glibc)` and
#      `vm-debian-template-test` boots a `debian-13` AppVM (tsc clocksource, dynamic
#      `/usr/local/bin/hvos-glibc-probe` -> `HVOS_DEBIAN_GLIBC_OK`), persists `/home` across a
#      root-CoW reset (`HVOS_DEBIAN_TEMPLATE_OK`).
#   2. `sys-usb` isolated USB passthrough: `usb-ls` enumerates the QEMU xHCI fixtures,
#      `sys-usb-test` proves `[DISP]` deny (`usb-deny` in `sec-audit`), `[VAULT]`/`[WORK]`
#      attach + in-guest exposure, clean `usb-detach` and `sys-usb-restart` (`HVOS_USB_OK`).
#   3. At-rest encryption & poweroff: `crypt-status` starts `locked` (fail-closed locked phase,
#      `HVOS_CRYPT_LOCKED_OK` audited as `crypt-locked`), `crypt-test` unlocks ChaCha20-Poly1305
#      `/home` with zero plaintext sector leak + tamper reject + persist (`HVOS_CRYPT_OK`),
#      `crypt-unlock`/`crypt-lock` lifecycle zeroizes the key, then `dom0> poweroff` tears down
#      everything and soft-offs QEMU via ACPI `S5` (exit 0).
# Asserts all HVOS markers, `mem: free=` before == after, and zero `kind=7` (TRACE_FAULT) entries
# -> PASS: 44.3.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"

# Refresh the guest /init (REAL_INIT carries the card 44.0/44.1/44.2 arms) and the Alpine
# rootfs image (`hvos_usb_attach` arm), then build the release ISO with the dom0 shell.
cargo xtask build-linux-guest >/dev/null 2>&1 || fail "build-linux-guest failed"
cargo xtask build-alpine-guest >/dev/null 2>&1 || fail "build-alpine-guest failed"
cargo xtask build-debian-trixie || fail "build-debian-trixie failed"
build_iso --dom0-shell

HVOS_GUI_TEMPLATE=debian HVOS_SLIRP_EXT=1 cargo xtask test-qemu --image target/hvos.iso --name p443-e2e --kvm --timeout 1200 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-template list\nvm-template info debian-13\nvm-debian-template-test\nmem\nusb-ls\nsys-usb-test\nmem\ncrypt-status\ncrypt-test\ncrypt-status\ncrypt-unlock wrong-pass\ncrypt-status\ncrypt-unlock hvos-crypt-gate-passphrase\ncrypt-status\ncrypt-lock\ncrypt-status\nsec-audit\nmem\npoweroff\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect 'dom0> ' \
  --expect 'debian-13(id=4,glibc)' \
  --expect 'vm-template: info name=debian-13 id=4 family=debian libc=glibc' \
  --expect 'HVOS_GUEST_CLOCKSOURCE_OK current=tsc' \
  --expect 'HVOS_DEBIAN_GLIBC_OK version=' \
  --expect 'HVOS_DEBIAN_TEMPLATE_OK template=debian-13' \
  --expect 'usb-ls: 1:2 096e:0853 class=vendor FIDO2/U2F security key attached=sys-usb' \
  --expect 'HVOS_GUEST_USB_EXPOSED dev=1:2' \
  --expect 'HVOS_USB_OK' \
  --expect 'crypt-status: state=locked cipher=ChaCha20-Poly1305 slices=0' \
  --expect 'HVOS_CRYPT_LOCKED_OK' \
  --expect 'HVOS_CRYPT_WRITE_OK' \
  --expect 'HVOS_CRYPT_PERSIST_OK' \
  --expect 'HVOS_CRYPT_OK' \
  --expect 'error: crypt-unlock: volume header verification failed' \
  --expect 'crypt-unlock: unlocked 2 persist0 slices' \
  --expect 'crypt-status: state=unlocked cipher=ChaCha20-Poly1305 slices=2' \
  --expect 'crypt-lock: volume key zeroized' \
  --expect 'sec-audit: ' \
  --expect 'crypt-locked dom=' \
  --expect 'crypt-unlock dom=' \
  --expect 'crypt-tamper dom=' \
  --expect 'crypt-lock dom=' \
  --expect 'poweroff:' \
  --expect 'bye' \
  --not 'HVOS_DEBIAN_PHASE_CHECK_FAIL' --not 'HVOS_DEBIAN_GLIBC_FAIL' \
  --not 'HVOS_USB_FAIL' --not 'HVOS_GUEST_USB_FAIL' \
  --not 'HVOS_CRYPT_LOCKED_FAIL' --not 'HVOS_CRYPT_WRITE_FAIL' --not 'HVOS_CRYPT_PERSIST_FAIL' \
  --not 'crypt-test: tampered ciphertext was not rejected' \
  --not 'plaintext marker leaked' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 44 end-to-end integration test failed"

LOG="target/qemu-test/p443-e2e.log"

# 1. debian-13 (glibc) template: listing, tsc clocksource, dynamic glibc probe, /home + CoW reset.
grep -a -q 'vm-template: templates .*debian-13(id=4,glibc)' "$LOG" \
  || fail "vm-template list did not report debian-13 (glibc)"
grep -a -q 'vm-template: info name=debian-13 id=4 family=debian libc=glibc' "$LOG" \
  || fail "vm-template info debian-13 did not report the Debian glibc template"
grep -a -q 'HVOS_GUEST_CLOCKSOURCE_OK current=tsc' "$LOG" \
  || fail "debian-13 AppVM did not select the tsc clocksource"
grep -a -q 'HVOS_DEBIAN_GLIBC_OK version=' "$LOG" \
  || fail "debian-13 AppVM did not execute the dynamic glibc probe"
grep -a -q 'HVOS_DEBIAN_TEMPLATE_OK template=debian-13' "$LOG" \
  || fail "debian-13 template test did not report HVOS_DEBIAN_TEMPLATE_OK"
grep -a -q 'HVOS_DEBIAN_PHASE_CHECK_OK keep=present wipe=gone' "$LOG" \
  || fail "debian-13 /home persistence across CoW reset not verified"

# 2. sys-usb: QEMU xHCI fixtures, [DISP] deny + audit, [VAULT]/[WORK] attach, clean detach.
grep -a -q 'usb-ls: 1:2 096e:0853 class=vendor FIDO2/U2F security key' "$LOG" \
  || fail "usb-ls did not enumerate the FIDO2/U2F security key"
grep -a -q 'usb-ls: 1:3 46f4:0001 class=mass-storage USB mass-storage' "$LOG" \
  || fail "usb-ls did not enumerate the USB mass-storage device"
grep -a -q 'usb-ls: 1:4 0627:0003 class=HID QEMU USB keyboard' "$LOG" \
  || fail "usb-ls did not enumerate the QEMU USB keyboard"
grep -a -q 'sys-usb-test: usb-attach to \[DISP\] d[0-9]* denied (-EPERM, audited)' "$LOG" \
  || fail "[DISP] usb-attach was not denied"
grep -a -q 'sys-usb-test: usb-attach to \[VAULT\] d[0-9]* exposed' "$LOG" \
  || fail "[VAULT] usb-attach did not succeed"
grep -a -q 'HVOS_GUEST_USB_EXPOSED dev=1:2 096e:0853 FIDO2/U2F security key' "$LOG" \
  || fail "USB device was not exposed inside the target [WORK] AppVM"
grep -a -q 'sys-usb-test: usb-detach revoked cleanly' "$LOG" \
  || fail "usb-detach did not revoke access"
grep -a -q 'usb-deny dom=[0-9]* dev=1:2 zone=DISP kind=key' "$LOG" \
  || fail "sec-audit did not decode the [DISP] usb-deny record"
grep -a -q 'HVOS_USB_OK sys_usb=restarted acl=disp_deny' "$LOG" \
  || fail "sys-usb-test did not report HVOS_USB_OK"

# 3. At-rest encryption: locked-by-default fail-closed, unlock, zero plaintext leak, tamper
#    rejection, persistence across restart, key zeroization, sec-audit crypt rows.
grep -a -q 'crypt-status: state=locked cipher=ChaCha20-Poly1305 slices=0 verified=0 failed=0 key=zeroized' "$LOG" \
  || fail "crypt-status did not start locked with a zeroized key"
grep -a -q 'HVOS_CRYPT_LOCKED_OK' "$LOG" \
  || fail "locked encrypted /home did not fail closed inside the guest"
grep -a -q 'crypt-test: locked fail-closed phase done' "$LOG" \
  || fail "locked fail-closed phase did not complete"
grep -a -q 'crypt-test: unlocked slices=2 state=unlocked' "$LOG" \
  || fail "crypt-test did not verify + unlock 2 slices"
grep -a -q 'HVOS_CRYPT_WRITE_OK' "$LOG" \
  || fail "guest did not write /home/crypt-secret.txt on the unlocked slice"
grep -a -q 'crypt-test: raw ciphertext scan home_lba=47096 leak=0' "$LOG" \
  || fail "raw persist0 ciphertext scan did not confirm zero plaintext leak"
grep -a -q 'crypt-test: tamper_detected=1' "$LOG" \
  || fail "tampered ciphertext was not rejected by Poly1305 verification"
grep -a -q 'HVOS_CRYPT_PERSIST_OK' "$LOG" \
  || fail "plaintext /home marker did not persist across restart"
grep -a -q 'HVOS_CRYPT_OK locked_default=1 unlocked=1 persist=1 ciphertext=ok tamper=rejected lock_zeroized=1' "$LOG" \
  || fail "crypt-test did not report HVOS_CRYPT_OK"
grep -a -q 'error: crypt-unlock: volume header verification failed' "$LOG" \
  || fail "wrong passphrase did not fail closed"
grep -a -q 'crypt-unlock: unlocked 2 persist0 slices (ChaCha20-Poly1305, header verified)' "$LOG" \
  || fail "crypt-unlock CLI did not unlock 2 slices"
grep -a -q 'crypt-status: state=unlocked cipher=ChaCha20-Poly1305 slices=2' "$LOG" \
  || fail "crypt-status did not report unlocked state"
grep -a -q 'crypt-lock: volume key zeroized, persist0 slices locked' "$LOG" \
  || fail "crypt-lock CLI did not zeroize the key"
grep -a -q 'crypt-status: state=locked cipher=ChaCha20-Poly1305 slices=2' "$LOG" \
  || fail "crypt-status did not return to locked after crypt-lock"
grep -a -q 'crypt-locked dom=' "$LOG" || fail "sec-audit did not decode crypt-locked"
grep -a -q 'crypt-unlock dom=' "$LOG" || fail "sec-audit did not decode crypt-unlock"
grep -a -q 'crypt-lock dom=' "$LOG" || fail "sec-audit did not decode crypt-lock"
grep -a -q 'crypt-tamper dom=' "$LOG" || fail "sec-audit did not decode crypt-tamper"

# 4. poweroff performed orderly teardown + ACPI S5 and printed bye.
grep -a -q 'poweroff: stopped session=' "$LOG" || fail "poweroff teardown line missing"
grep -a -q -e '-> ACPI S5' "$LOG" || fail "poweroff did not reach ACPI S5"
grep -a -q 'bye' "$LOG" || fail "poweroff did not print bye"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "44.3"
