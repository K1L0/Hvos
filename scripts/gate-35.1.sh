#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

build_iso --dom0-shell

cargo xtask test-qemu --image target/hvos.iso --name p351 --kvm --timeout 60 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 2 \
  --input '\r\r\rmem\nvm-q35-boot-test\nmem\nquit\n' \
  --expect '[acpi] hw:' \
  --expect 'HVOS_TSC_CAL_OK' \
  --expect '[pci] host scan: mode=ecam' \
  --expect 'dom0> ' \
  --expect 'HVOS_Q35_ACPI_TSC_OK' \
  --expect 'ps2_post_gui=1' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Q35 ACPI/MCFG/TSC & post-GUI PS/2 boot test failed"

mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p351.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "35.1"
