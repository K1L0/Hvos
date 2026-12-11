#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
NVME_IMG="target/qemu-test/p352-nvme.img"
rm -f "$NVME_IMG"
truncate -s 32M "$NVME_IMG"

cargo xtask test-qemu --image target/hvos.iso --name p352 --kvm --timeout 60 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 2 \
  --qemu-arg -drive --qemu-arg "file=${NVME_IMG},format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=phys-ssd-352,drive=nvme0" \
  --input '\r\r\rmem\nhw-report\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect '=== hvOS Hardware Readiness Report ===' \
  --expect 'CPU: vendor=' \
  --expect 'RAM: free=' \
  --expect 'ACPI/PCIe: rsdp=' \
  --expect 'NVMe: ' \
  --expect 'NIC: ' \
  --expect 'HVOS_HW_REPORT_OK cpus=2' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "hw-report diagnostics test failed"

rm -f "$NVME_IMG"

mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p352.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "35.2"
