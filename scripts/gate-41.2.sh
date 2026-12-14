#!/usr/bin/env bash
# Card 41.2: `dom0> vm-template` manager gate. A single KVM session runs the `vm-template` CLI
# end-to-end: `vm-template list` (built-in alpine-gui/alpine-base catalog), `vm-template clone
# alpine-gui work` (CowPersist: bind + DISK_ATTACH_COW_SLICE/HOME_SLICE, boot the [WORK] AppVM which
# stamps /home/keep-me.txt + /etc/wipe-me.txt), `vm-template reset-cow` (restores the pristine CoW
# slice + bumps cow_gen 0->1 while /home is untouched), and a respawn on the same slot that proves
# /home/keep-me.txt survived while /etc/wipe-me.txt is gone. Asserts HVOS_VM_TEMPLATE_OK, mem: free=
# before == after, and zero TRACE_FAULT entries. The guest-side markers (HVOS_COW_TPL_WRITE_OK /
# HVOS_COW_TPL_RESET_OK) are emitted on ttyS0 and asserted here too.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "host unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p412-vm-template --kvm --timeout 420 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nvm-template list\nvm-template-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'vm-template: templates alpine-gui(id=1) alpine-base(id=2)' \
  --expect HVOS_COW_TPL_WRITE_OK \
  --expect HVOS_COW_TPL_RESET_OK \
  --expect HVOS_VM_TEMPLATE_OK \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "vm-template manager test failed"

LOG=target/qemu-test/p412-vm-template.log

# The cloned child must be listed as a bound [WORK] alpine-gui AppVM at cow_gen=0 before the reset.
grep -aq 'vm-template: appvm .*zone=work .*template=alpine-gui .*mode=cow-persist .*cow_gen=0' "$LOG" \
  || fail "vm-template list did not show the bound [WORK] alpine-gui child at cow_gen=0"
# The reset must report the bumped generation.
grep -aq 'vm-template: reset-cow dom=d[0-9][0-9]* cow_gen=1' "$LOG" \
  || fail "vm-template reset-cow did not bump cow_gen to 1"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "41.2"
