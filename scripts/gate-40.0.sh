#!/usr/bin/env bash
# Card 40.0: host `cargo xtask pack-hvpkg` bundle builder + multi-chunk File Diode streaming
# (`hvpkg-pack-test`). Packs and --verify's a multi-file directory into a deterministic `.hvpkg`
# bundle on the host, then runs `hvpkg-pack-test` under KVM asserting `HVOS_HVPKG_PACK_OK`, zero
# leaked frames and zero TRACE_FAULT.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
need_cmd openssl
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"

# --- Host-side pack + verify round-trip (deterministic tar.gz of a multi-file directory). ---
mkdir -p target/qemu-test/hvpkg-pack-src/sub
printf 'HVOS_PACK_40_0_A\n' > target/qemu-test/hvpkg-pack-src/a.txt
printf 'HVOS_PACK_40_0_B\n' > target/qemu-test/hvpkg-pack-src/sub/b.txt
printf 'HVOS_PACK_40_0_ROOT\n' > target/qemu-test/hvpkg-pack-src/root.txt

cargo xtask pack-hvpkg --name hvos-packprobe --version 1.0.0 --zones work,disp \
  --format tar.gz --run-hook \
  --input target/qemu-test/hvpkg-pack-src \
  --out target/qemu-test/hvpkg-pack-src.hvpkg \
  || fail "pack-hvpkg failed to pack a directory"
need_file target/qemu-test/hvpkg-pack-src.hvpkg

cargo xtask pack-hvpkg --verify target/qemu-test/hvpkg-pack-src.hvpkg \
  || fail "pack-hvpkg --verify rejected a freshly packed bundle"

# Verify the bundle is deterministic: a second pack of the same source must be byte-identical.
cargo xtask pack-hvpkg --name hvos-packprobe --version 1.0.0 --zones work,disp \
  --format tar.gz --run-hook \
  --input target/qemu-test/hvpkg-pack-src \
  --out target/qemu-test/hvpkg-pack-src.2.hvpkg \
  || fail "pack-hvpkg failed to re-pack"
cmp -s target/qemu-test/hvpkg-pack-src.hvpkg target/qemu-test/hvpkg-pack-src.2.hvpkg \
  || fail "pack-hvpkg output is not deterministic"

build_iso --dom0-shell

mkdir -p target/qemu-test
cargo xtask test-qemu --image target/hvos.iso --name p400-hvpkg-pack --kvm --timeout 200 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --input '\r\r\rmem\nhvpkg-pack-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVOS_HVPKG_PACK_OK' \
  --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "hvpkg-pack-test failed"

# Verify the report line carries the expected chunked-transfer markers.
sed -n '/dom0> /,$p' target/qemu-test/p400-hvpkg-pack.log \
  | grep -a -q 'chunks=32 format=tar.gz hook=yes cache=ext' \
  || fail "hvpkg-pack-test did not report chunked tar.gz transfer"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p400-hvpkg-pack.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p400-hvpkg-pack.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "40.0"
