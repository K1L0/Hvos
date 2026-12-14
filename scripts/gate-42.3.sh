#!/usr/bin/env bash
# Card 42.3: Batch 42 end-to-end integration gate (`v3.3.0`). A single KVM session runs with
# `HVOS_GUI_TEMPLATE=xfce` (the read-only `gui0` slot carries `xfce-rootfs.ext4`) and exercises
# the full Batch 42 lifecycle in order:
#   `desktop-detach-test` (detach Ctrl+Shift+Q / vm-attach / vm-session-stop, card 42.0) ->
#   `gpu-dirty-rect-test` (FOCUS_TAKE_DIRTY_RECT + FOCUS_BLIT_RECT fast path, card 42.1) ->
#   `xfce-desktop-test` (XFCE4 + Firefox ESR template, `HVOS_REAL_XFCE_SESSION_OK`, card 42.2).
# Asserts HVOS_DESKTOP_DETACH_OK, HVOS_GPU_DIRTY_RECT_OK, HVOS_REAL_XFCE_SESSION_OK and
# HVOS_XFCE_DESKTOP_OK, `mem: free=` before == after, and zero `kind=7` (TRACE_FAULT) entries
# -> PASS: 42.3.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-xfce || fail "build-alpine-xfce failed"
# Keep the fast openbox template cached so later gates stay untouched/fast.
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
truncate -s 280M target/qemu-test/nvme-42.3.img

HVOS_GUI_TEMPLATE=xfce cargo xtask test-qemu --image target/hvos.iso --name p423-e2e --kvm --timeout 900 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-42.3.img,format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --input '\r\r\rmem\ndesktop-detach-test\ngpu-dirty-rect-test\nxfce-desktop-test\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect 'dom0> ' \
  --expect 'desktop-detach-test: detached' \
  --expect HVOS_DESKTOP_DETACH_OK \
  --expect 'gpu-dirty-rect-test: pending damage 64x48+120+96' \
  --expect HVOS_GPU_DIRTY_RECT_OK \
  --expect HVOS_REAL_XFCE_SESSION_OK \
  --expect HVOS_XFCE_DESKTOP_OK \
  --expect bye \
  --not HVOS_DESKTOP_DETACH_FAIL \
  --not HVOS_GPU_DIRTY_RECT_FAIL \
  --not HVOS_REAL_XFCE_FAIL \
  --not HVOS_XFCE_DESKTOP_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 42 end-to-end lifecycle test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p423-e2e.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`; matching the literal word
# would also match help text such as "zero TRACE_FAULT").
FAULT_COUNT=$(grep -a -c 'kind=7' target/qemu-test/p423-e2e.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "42.3"
