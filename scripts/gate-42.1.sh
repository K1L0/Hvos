#!/usr/bin/env bash
# Card 42.1: dirty-rect virtio-gpu scanout fast path. A single KVM session boots a graphical
# [WORK] guest that paints one full frame, settles, then reports an isolated 64x48 damage update
# at (120, 96). `dom0> gpu-dirty-rect-test` consumes that damage with FOCUS_TAKE_DIRTY_RECT,
# verifies the bounded box against PerfStats, proves FOCUS_BLIT_RECT restores exactly the target
# viewport rectangle (whole-framebuffer checksum returns to baseline), checks edge clipping and
# invalid-domain/-EINVAL rejection, and asserts HVOS_GPU_DIRTY_RECT_OK, mem: free= before == after,
# and zero TRACE_FAULT -> PASS: 42.1.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-gui --force || fail "build-alpine-gui failed"

build_iso --dom0-shell

cargo xtask test-qemu --image target/hvos.iso --name p421-dirty-rect --kvm --timeout 600 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\ngpu-dirty-rect-test\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'gpu-dirty-rect-test: pending damage 64x48+120+96' \
  --expect HVOS_GPU_DIRTY_RECT_OK --expect bye \
  --not HVOS_GPU_DIRTY_RECT_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "dirty-rect scanout fast-path test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p421-dirty-rect.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`; matching the literal word
# would also match help text such as "zero TRACE_FAULT").
FAULT_COUNT=$(grep -a -c 'kind=7' target/qemu-test/p421-dirty-rect.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "42.1"
