#!/usr/bin/env bash
# Card 47.3: Batch 47 Practical Multicore v1 gate (`v3.7.0`).
# A single KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=xfce HVOS_ATTACH_DEBIAN=1
# HVOS_SLIRP_EXT=1`) verifies all three Batch 47 deliverables end-to-end:
#   1. Static asymmetric core partitioning (Card 47.2):
#      - `[smp] pin layout: mode=asymmetric cpus=4 dom0=0 svc=1 guests=2..=3`
#      - `dom0` pinned to `[0]`, `sys-net`/`sys-firewall`/`sys-vpn`/`sys-usb` pinned to `[1]`,
#        2-vCPU guests (`[1: GUI]`) pinned to `[2,3]` and 1-vCPU guests pinned to `[2]`/`[3]`,
#        with zero `[smp] migration violation` panics.
#   2. Per-device lock split & interrupt-safe host-FB blits (Card 47.1):
#      - Concurrent GPU repaints (`HVOS_REAL_XFCE_SESSION_OK`) + live/SLIRP network traffic +
#        multi-tab (`[1: GUI]` + `[2: WORK]` + `[+ DEB]` `debian-13` glibc) activity with zero
#        `[lock]` panics and zero lockups.
#   3. Async Core 1 service-domain pump (Card 47.3):
#      - `desktop_session_run` pumps `sys-firewall` + `sys-net` asynchronously on Core 1 via
#        `Hc::DomSmpRun(SMP_RUN_SUBMIT_SLICE)` without blocking Core 0 (`HVOS_ASYNC_NET_OK`),
#        survives `vm-attach --ticks 200` and tears down cleanly via `vm-session-stop`.
#   4. `mem: free=` before == after across every milestone and zero `kind=7` (`TRACE_FAULT`)
#      entries -> PASS: 47.0.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"

cargo xtask build-linux-guest >/dev/null 2>&1 || fail "build-linux-guest failed"
cargo xtask build-alpine-guest >/dev/null 2>&1 || fail "build-alpine-guest failed"
cargo xtask build-alpine-xfce >/dev/null || fail "build-alpine-xfce failed"
cargo xtask build-debian-trixie >/dev/null || fail "build-debian-trixie failed"
build_iso --dom0-shell

HVOS_GUI_TEMPLATE=xfce HVOS_ATTACH_DEBIAN=1 HVOS_SLIRP_EXT=1 cargo xtask test-qemu --image target/hvos.iso --name p470-e2e --kvm --timeout 1800 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nhv-trace clear\nvm-xfce-desktop --ticks 1500\nvm-attach --ticks 200\nvm-session-stop\nmem\nvm-topbar-test\nmem\nvm-live-net-test\nhv-trace dump\nmem\nquit\n' \
  --expect '[smp] pin layout: mode=asymmetric cpus=4 dom0=0 svc=1 guests=2..=3' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect '[smp] pin d1 name=dom0 role=dom0 cpus=[0]' \
  --expect 'dom0> ' \
  --expect 'alpine-xfce: live internet wired (sys-firewall=d' \
  --expect 'HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1' \
  --expect 'HVOS_ASYNC_NET_OK ' \
  --expect 'desktop: detached to dom0>' \
  --expect 'vm-session-stop: stopped desktop session' \
  --expect 'HVOS_TOPBAR_STATE_OK ' \
  --expect 'HVOS_DEBIAN_GLIBC_OK ' \
  --expect 'HVOS_TOPBAR_CTRL_OK ' \
  --expect 'HVOS_LIVENET_OK ' \
  --expect 'HVOS_TRACE_OK ' \
  --expect 'bye' \
  --not '[lock]' \
  --not 'migration violation' \
  --not 'HVOS_REAL_XFCE_FAIL' \
  --not 'HVOS_XFCE_DESKTOP_FAIL' \
  --not 'HVOS_LIVETEST_RTC_FAIL' \
  --not 'HVOS_LIVETEST_GUI_HTTP_FAIL' \
  --not 'HVOS_LIVETEST_WORK_HTTP_FAIL' \
  --not 'HVOS_LIVETEST_WORK_BLOCKED_PORT_FAIL' \
  --not 'HVOS_LIVETEST_WORK_BLOCKED_LAN_FAIL' \
  --not 'HVOS_LIVETEST_VAULT_AIRGAP_FAIL' \
  --not 'HVOS_LIVE_NET_FALLBACK' \
  --not 'vm-topbar-test:' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 47 Practical Multicore v1 gate failed"

LOG="target/qemu-test/p470-e2e.log"

# 1. Static asymmetric core pinning (Card 47.2).
grep -a -q '\[smp\] pin layout: mode=asymmetric cpus=4 dom0=0 svc=1 guests=2\.\.=3' "$LOG" \
  || fail "missing asymmetric 4-core pin layout banner"
grep -a -q '\[smp\] pin d1 name=dom0 role=dom0 cpus=\[0\]' "$LOG" \
  || fail "dom0 was not pinned to Core 0"
for svc in sys-net sys-firewall sys-vpn sys-usb; do
  grep -a -q "\[smp\] pin d[0-9]* name=${svc} role=service cpus=\[1\]" "$LOG" \
    || fail "service domain ${svc} was not pinned to Core 1"
done
grep -a -q '\[smp\] pin d[0-9]* name=GUI role=guest cpus=\[2,3\]' "$LOG" \
  || fail "2-vCPU [1: GUI] guest was not pinned monotonically to [2,3]"
grep -a -q '\[smp\] pin d[0-9]* name=.* role=guest cpus=\[2\]' "$LOG" \
  || fail "no 1-vCPU guest pinned to Core 2"
grep -a -q '\[smp\] pin d[0-9]* name=.* role=guest cpus=\[3\]' "$LOG" \
  || fail "no 1-vCPU guest pinned to Core 3"

# 2. Async Core 1 service-domain pump telemetry (Card 47.3).
grep -a -q 'HVOS_ASYNC_NET_OK kicks_sn=[1-9][0-9]* kicks_fw=[0-9]* kicks_vpn=[0-9]* tx=[0-9]* rx=[0-9]*' "$LOG" \
  || fail "desktop_session_run did not report active async Core 1 kicks in HVOS_ASYNC_NET_OK"

# 3. Concurrent GPU + live SLIRP network + multi-tab (`[1: GUI]` + `[2: WORK]` + `[+ DEB]`).
grep -a -q 'HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1' "$LOG" \
  || fail "XFCE4 desktop did not start cleanly under multicore pinning"
grep -a -q 'HVOS_DEBIAN_GLIBC_OK version=' "$LOG" \
  || fail "debian-13 [+ DEB] tab did not boot cleanly"
grep -a -q 'HVOS_LIVETEST_GUI_HTTP_OK' "$LOG" \
  || fail "[1: GUI] live SLIRP HTTP fetch failed"
grep -a -q 'HVOS_LIVETEST_WORK_HTTP_OK' "$LOG" \
  || fail "[2: WORK] live SLIRP HTTP fetch failed"
grep -a -q 'HVOS_LIVENET_OK sys_firewall=d[0-9]* sys_net=d[0-9]* allowed=[1-9][0-9]* denied=[1-9][0-9]* relayed=[1-9][0-9]* relay_failed=0 ' "$LOG" \
  || fail "vm-live-net-test did not report expected allowed/denied/relayed counters"
grep -a -q 'vm-session-stop: stopped desktop session' "$LOG" \
  || fail "vm-session-stop did not tear the desktop session down"

# 4. Zero leaked frames across every `mem` checkpoint.
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 4 ] || fail "expected at least four mem lines, got ${#M[@]}"
for v in "${M[@]}"; do
  [ "$v" = "${M[0]}" ] || fail "frames leaked: baseline free=${M[0]}, observed free=$v"
done

# 5. Zero TRACE_FAULT (`kind=7`), zero lock-order panics, zero migration violations.
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "47.0"
