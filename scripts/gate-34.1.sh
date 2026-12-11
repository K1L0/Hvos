#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi --quiet || fail "hv-abi unit tests failed"
cargo test -p virtio-modern --quiet || fail "virtio-modern unit tests failed"
cargo test -p xtask --quiet || fail "xtask unit tests failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
debugfs -R "stat /var/cache/fontconfig/CACHEDIR.TAG" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing /var/cache/fontconfig/CACHEDIR.TAG"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p341 --kvm --timeout 180 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-perf-bench\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_PERF_RDTSC_OK \
  --expect HVOS_PERF_SHIFT_OK --expect HVOS_PERF_OPT_OK --expect bye \
  --not HVOS_PERF_SHIFT_FAIL --not HVOS_PERF_BENCH_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Dirty-rect blit & fast-path VMEXIT benchmark failed"
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p341.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "34.1"
