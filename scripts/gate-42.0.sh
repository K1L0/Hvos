#!/usr/bin/env bash
# Card 42.0: detachable desktop compositor sessions. A single KVM session launches the
# [GUI] + [VAULT] tab session, detaches with Ctrl+Shift+Q semantics (domains verified alive via
# `domain_alive` + `vm-template list`), re-attaches with `vm-attach --ticks 10`, stops the
# session with `vm-session-stop`, proves `vm-attach` then reports no session, and asserts
# HVOS_DESKTOP_DETACH_OK, mem: free= before == after, and zero TRACE_FAULT -> PASS: 42.0.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-gui --force || fail "build-alpine-gui failed"

build_iso --dom0-shell

mkdir -p target/qemu-test
truncate -s 280M target/qemu-test/nvme-42.0.img

# Real interactive desktop path: [GUI] runs Xorg/Openbox on the Alpine rootfs + read-only
# gui-rootfs, [VAULT] is air-gapped. The host persistence disk is the NVMe the tabs flush to.
cargo xtask test-qemu --image target/hvos.iso --name p420-detach --kvm --timeout 600 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-42.0.img,format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --input '\r\r\rmem\nhelp\nhelp --tests\ndesktop-detach-test\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
  --expect 'Desktop & Tabs:' --expect 'Templates & Snapshots:' \
  --expect 'Packages & Security:' --expect 'System & Diagnostics:' \
  --expect "run 'help --tests' for automated verification suites" \
  --expect 'verification suites:' \
  --expect 'desktop-detach-test: detached' \
  --expect 'vm-attach: resuming desktop compositor' \
  --expect 'vm-session-stop: stopped desktop session' \
  --expect HVOS_DESKTOP_DETACH_OK --expect bye \
  --not HVOS_DESKTOP_DETACH_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "desktop detach/attach/stop session test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p420-detach.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder. The dump tags each event with
# `kind=7`; matching the literal word would also match the help text (`zero TRACE_FAULT`).
FAULT_COUNT=$(grep -a -c 'kind=7' target/qemu-test/p420-detach.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "42.0"
