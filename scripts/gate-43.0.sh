#!/usr/bin/env bash
# Card 43.0: Stable guest TSC clocksource + low-latency compositor scheduling.
# A single KVM session boots the XFCE4 template, runs `xfce-desktop-test` (full desktop
# green, `HVOS_XFCE_DESKTOP_OK`), then launches `vm-xfce-desktop` (detach path) and checks:
#   - guest `/sys/.../current_clocksource` is `tsc` (`HVOS_GUEST_CLOCKSOURCE_OK current=tsc`)
#   - idle flight-recorder delta after `hv-trace clear` + `vm-attach --ticks 200` is sharply
#     reduced (no HLT storm on CPU 0)
#   - `mem: free=` before == after (zero leaked frames) and zero `kind=7` TRACE_FAULT entries
# -> PASS: 43.0.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-xfce || fail "build-alpine-xfce failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
build_iso --dom0-shell

HVOS_GUI_TEMPLATE=xfce cargo xtask test-qemu --image target/hvos.iso --name p430-tsc --kvm --timeout 900 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nhv-trace clear\nxfce-desktop-test\nmem\nvm-xfce-desktop --ticks 1500\nhv-trace clear\nvm-attach --ticks 200\nhv-trace stats\nmem\nvm-session-stop\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect 'dom0> ' \
  --expect HVOS_REAL_XFCE_SESSION_OK \
  --expect HVOS_XFCE_DESKTOP_OK \
  --expect 'HVOS_GUEST_CLOCKSOURCE_OK current=tsc' \
  --expect 'desktop: detached to dom0>' \
  --expect HVOS_TRACE_OK \
  --expect bye \
  --not HVOS_REAL_XFCE_FAIL --not HVOS_XFCE_DESKTOP_FAIL --not HVOS_DESKTOP_DETACH_FAIL \
  --not HVOS_GUEST_CLOCKSOURCE_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "guest TSC clocksource / desktop test failed"

LOG="target/qemu-test/p430-tsc.log"
grep -a -q 'HVOS_GUEST_CLOCKSOURCE_OK current=tsc ' "$LOG" \
  || fail "guest did not select the tsc clocksource"
grep -a -q 'clocksource: Switched to clocksource tsc' "$LOG" \
  || fail "Linux guest did not switch to clocksource tsc"
if grep -a -q 'clocksource: Switched to clocksource acpi_pm' "$LOG"; then
  fail "guest fell back to acpi_pm clocksource"
fi

# Idle flight-recorder delta: CPU 0 runs dom0's compositor loop; the focused guest executes
# on spare APs via DomSmpRun and idle HLT waits are absorbed host-side. 200 compositor ticks
# must stay well below the old ~216k exits/s HLT storm (~20k events measured with the fix).
CPU0_TOTAL="$(sed -n '/dom0> hv-trace stats/,$p' "$LOG" \
  | grep -a -m1 '\[trace\] CPU 0:' \
  | sed -n 's/.*total=\([0-9][0-9]*\).*/\1/p')"
[ -n "$CPU0_TOTAL" ] || fail "missing CPU 0 trace stats"
IDLE_LIMIT=60000
[ "$CPU0_TOTAL" -le "$IDLE_LIMIT" ] \
  || fail "idle CPU 0 trace delta too high: $CPU0_TOTAL (limit $IDLE_LIMIT over 200 ticks)"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "43.0"
