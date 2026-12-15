#!/usr/bin/env bash
# Card 44.2: at-rest storage encryption (persist0 / home) + bare-metal UEFI/ACPI shutdown polish gate.
# A single KVM q35 session runs:
#   - `crypt-status` starts locked (no key, ChaCha20-Poly1305, 0 slices).
#   - `crypt-test`: a [WORK] AppVM on the locked encrypted persist0 slices fails closed
#     (`HVOS_CRYPT_LOCKED_OK`, audited `crypt-locked`), the slices are encrypted in place
#     (ChaCha20-Poly1305 ciphertext + Poly1305 tag sidecar), `crypt-unlock` verifies the volume
#     header, a booted AppVM writes /home/crypt-secret.txt (`HVOS_CRYPT_WRITE_OK`), dom0 scans the
#     raw persist0 sectors (zero plaintext marker leak), a tampered ciphertext byte is rejected by
#     the Poly1305 tag check (`crypt-tamper`), a respawn confirms /home persisted across restart
#     (`HVOS_CRYPT_PERSIST_OK`), `crypt-lock` zeroizes the key, and teardown leaks no frames
#     (`HVOS_CRYPT_OK`).
#   - CLI: wrong `crypt-unlock` fails closed, `crypt-unlock hvos-crypt-gate-passphrase` unlocks
#     2 slices, `crypt-status` shows unlocked/present, `crypt-lock` zeroizes `key=zeroized`,
#     `sec-audit` decodes crypt-unlock/crypt-lock/crypt-locked/crypt-tamper.
#   - `poweroff`: orderly teardown (session/infra/apps) + ACPI S5 soft-off; QEMU exits with status
#     0 (ACPI S5 powerdown / isa-debug-exit), `mem: free=` before == after and zero `kind=7`
#     (TRACE_FAULT) entries -> PASS: 44.2.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
# Refresh the Linux guest /init (REAL_INIT has the card-44.2 crypt-phase arms) before the ISO build.
cargo xtask build-linux-guest >/dev/null 2>&1 || fail "build-linux-guest failed"
build_iso --dom0-shell

cargo xtask test-qemu --image target/hvos.iso --name p442-crypt --kvm --timeout 400 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1024M \
  --input '\r\r\rmem\ncrypt-status\ncrypt-test\ncrypt-status\ncrypt-unlock wrong-pass\ncrypt-status\ncrypt-unlock hvos-crypt-gate-passphrase\ncrypt-status\ncrypt-lock\ncrypt-status\nsec-audit\nmem\npoweroff\n' \
  --expect 'dom0> ' \
  --expect 'crypt-status: state=locked cipher=ChaCha20-Poly1305 slices=0' \
  --expect 'HVOS_CRYPT_OK' \
  --expect 'crypt-unlock: unlocked 2 persist0 slices' \
  --expect 'crypt-status: state=unlocked cipher=ChaCha20-Poly1305 slices=2' \
  --expect 'crypt-lock: volume key zeroized' \
  --expect 'poweroff:' \
  --expect 'bye' \
  --not 'HVOS_CRYPT_LOCKED_FAIL' --not 'HVOS_CRYPT_WRITE_FAIL' --not 'HVOS_CRYPT_PERSIST_FAIL' \
  --not 'crypt-test: tampered ciphertext was not rejected' \
  --not 'plaintext marker leaked' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "at-rest encryption / poweroff gate failed"

LOG="target/qemu-test/p442-crypt.log"

# Encrypted persist0 slices start locked at boot; locked access fails closed (audited).
grep -a -q 'crypt-status: state=locked cipher=ChaCha20-Poly1305 slices=0 verified=0 failed=0 key=zeroized' "$LOG" \
  || fail "crypt-status did not start locked with a zeroized key"
grep -a -q 'HVOS_CRYPT_LOCKED_OK' "$LOG" \
  || fail "locked encrypted /home did not fail closed inside the guest"
grep -a -q 'crypt-test: locked fail-closed phase done' "$LOG" \
  || fail "locked fail-closed phase did not complete"

# Unlocked: header verification, plaintext write, ciphertext scan and tamper rejection.
grep -a -q 'crypt-test: unlocked slices=2 state=unlocked' "$LOG" \
  || fail "crypt-unlock did not verify + unlock 2 slices"
grep -a -q 'HVOS_CRYPT_WRITE_OK' "$LOG" \
  || fail "guest did not write /home/crypt-secret.txt on the unlocked slice"
grep -a -q 'crypt-test: raw ciphertext scan home_lba=47096 leak=0' "$LOG" \
  || fail "raw persist0 ciphertext scan did not confirm zero plaintext leak"
grep -a -q 'crypt-test: tamper_detected=1' "$LOG" \
  || fail "tampered ciphertext was not rejected by Poly1305 verification"
grep -a -q 'HVOS_CRYPT_PERSIST_OK' "$LOG" \
  || fail "plaintext /home marker did not persist across restart"
grep -a -q 'HVOS_CRYPT_OK ' "$LOG" \
  || fail "HVOS_CRYPT_OK missing"

# CLI lifecycle: wrong passphrase fails closed, correct passphrase unlocks, crypt-lock zeroizes.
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

# sec-audit decodes the crypt events.
grep -a -q 'crypt-locked dom=' "$LOG" || fail "sec-audit did not decode crypt-locked"
grep -a -q 'crypt-unlock dom=' "$LOG" || fail "sec-audit did not decode crypt-unlock"
grep -a -q 'crypt-lock dom=' "$LOG" || fail "sec-audit did not decode crypt-lock"
grep -a -q 'crypt-tamper dom=' "$LOG" || fail "sec-audit did not decode crypt-tamper"

# poweroff performed orderly teardown + ACPI S5 and printed bye.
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

pass "44.2"
