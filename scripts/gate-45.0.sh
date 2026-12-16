#!/usr/bin/env bash
# Card 45.0: Live internet egress + CMOS RTC wall-clock sync for desktop AppVMs.
# A single KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=xfce` + `HVOS_SLIRP_EXT=1`,
# so SLIRP lives on non-RFC1918 203.0.113.0/24 with host responders) runs:
#   1. `vm-live-net-test`: unprivileged `sys-net` + `sys-firewall`; `[1: GUI]` (`hvos_livetest=gui
#      hvos_live_net=1`) and `[2: WORK]` (`hvos_livetest=work hvos_live_net=1`) sync their clock
#      from the host CMOS RTC (`hvos_rtc=<unix_epoch>` -> `HVOS_RTC_OK` / `HVOS_LIVETEST_RTC_OK`),
#      auto-configure `eth0` + `/etc/resolv.conf` (`HVOS_LIVE_NET_OK`), fetch
#      `http://203.0.113.10/` through `sys-firewall -> sys-net -> SLIRP` (`HVOS_LIVETEST_*_HTTP_OK`),
#      and WORK's blocked port 22 + RFC1918 `10.0.2.100` probes fail closed
#      (`HVOS_LIVETEST_WORK_BLOCKED_*_OK`) with `fw-deny` rows in `sec-audit`; `[VAULT]` stays
#      air-gapped (`HVOS_LIVETEST_VAULT_AIRGAP_OK`).
#   2. `vm-xfce-desktop --ticks 1500`: the real XFCE4 + Firefox ESR desktop auto-wires live
#      internet (`alpine-xfce: live internet wired (sys-firewall=... sys-net=...)`), the guest
#      RTC syncs and `eth0`/resolv.conf auto-configure, tabs detach cleanly, and
#      `vm-session-stop` returns `mem: free=` to baseline.
# Asserts all HVOS markers, `mem: free=` before == after, and zero `kind=7` (TRACE_FAULT)
# entries -> PASS: 45.0.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"

# Refresh the guest /init (new hvos_live_net / hvos_livetest arms + hvos_rtc parsing), the
# Alpine rootfs, and the XFCE template, then build the release ISO with the dom0 shell.
cargo xtask build-linux-guest >/dev/null 2>&1 || fail "build-linux-guest failed"
cargo xtask build-alpine-guest >/dev/null 2>&1 || fail "build-alpine-guest failed"
cargo xtask build-alpine-xfce || fail "build-alpine-xfce failed"
build_iso --dom0-shell

HVOS_GUI_TEMPLATE=xfce HVOS_SLIRP_EXT=1 cargo xtask test-qemu --image target/hvos.iso --name p450-e2e --kvm --timeout 1200 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-live-net-test\nsec-audit\nmem\nvm-xfce-desktop --ticks 1500\nvm-session-stop\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect 'dom0> ' \
  --expect 'HVOS_LIVENET_OK' \
  --expect 'fw-deny dom=' \
  --expect 'alpine-xfce: live internet wired (sys-firewall=d' \
  --expect 'HVOS_REAL_XFCE_SESSION_OK' \
  --expect 'desktop: detached to dom0>' \
  --expect 'vm-session-stop: stopped desktop session' \
  --expect 'bye' \
  --not 'HVOS_LIVETEST_RTC_FAIL' --not 'HVOS_LIVETEST_GUI_HTTP_FAIL' \
  --not 'HVOS_LIVETEST_WORK_HTTP_FAIL' --not 'HVOS_LIVETEST_WORK_BLOCKED_PORT_FAIL' \
  --not 'HVOS_LIVETEST_WORK_BLOCKED_LAN_FAIL' --not 'HVOS_LIVETEST_VAULT_AIRGAP_FAIL' \
  --not 'HVOS_LIVE_NET_FALLBACK' --not 'HVOS_RTC_MISSING' \
  --not 'HVOS_REAL_XFCE_FAIL' --not 'HVOS_XFCE_DESKTOP_FAIL' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "live internet + RTC sync gate failed"

LOG="target/qemu-test/p450-e2e.log"

# 1. Live egress gate: RTC sync, auto-net, HTTP fetch through sys-firewall -> sys-net.
# (Guest markers are checked by grep: the GUI/WORK/VAULT guests run concurrently, so their
# relative order in the serial log is not deterministic.)
grep -a -q 'HVOS_LIVE_NET_OK dev=eth0 ip=10\.0\.2\.15 gw=10\.0\.2\.2 dns=10\.0\.2\.3' "$LOG" \
  || fail "guest eth0/resolv.conf was not auto-configured at 10.0.2.15"
grep -a -q 'HVOS_LIVE_NET_OK dev=eth0 ip=10\.0\.2\.16 gw=10\.0\.2\.2 dns=10\.0\.2\.3' "$LOG" \
  || fail "guest eth0/resolv.conf was not auto-configured at 10.0.2.16"
grep -a -q 'HVOS_LIVETEST_RTC_OK now=17[0-9]\{8\}' "$LOG" \
  || fail "guest wall clock was not synced from the CMOS RTC (>= 2026 epoch)"
grep -a -q 'HVOS_RTC_OK epoch=' "$LOG" \
  || fail "guest did not report hvos_rtc epoch sync"
grep -a -q 'HVOS_LIVE_NET_OK dev=eth0 ip=10\.0\.2\.15 gw=10\.0\.2\.2 dns=10\.0\.2\.3' "$LOG" \
  || fail "guest eth0/resolv.conf was not auto-configured"
grep -a -q 'HVOS_LIVETEST_GUI_HTTP_OK' "$LOG" \
  || fail "[1: GUI] did not fetch HTTP through sys-firewall -> sys-net"
grep -a -q 'HVOS_LIVETEST_WORK_HTTP_OK' "$LOG" \
  || fail "[2: WORK] did not fetch HTTP through sys-firewall -> sys-net"
grep -a -q 'HVOS_LIVETEST_WORK_BLOCKED_PORT_OK' "$LOG" \
  || fail "[2: WORK] blocked port 22 probe did not fail closed"
grep -a -q 'HVOS_LIVETEST_WORK_BLOCKED_LAN_OK' "$LOG" \
  || fail "[2: WORK] RFC1918 probe did not fail closed"
grep -a -q 'HVOS_LIVETEST_VAULT_AIRGAP_OK' "$LOG" \
  || fail "[VAULT] did not stay air-gapped"
grep -a -q 'HVOS_LIVENET_OK sys_firewall=d[0-9]* sys_net=d[0-9]* allowed=[1-9][0-9]* denied=[1-9][0-9]* relayed=[1-9][0-9]* relay_failed=0 ' "$LOG" \
  || fail "vm-live-net-test did not report allowed + denied + relayed frames"

# 2. Audited default-deny: the blocked port + RFC1918 probes produced fw-deny rows.
grep -a -q 'fw-deny dom=[0-9]* zone=WORK dst=203\.0\.113\.10 proto=tcp port=22' "$LOG" \
  || fail "sec-audit did not record the blocked port 22 fw-deny"
grep -a -q 'fw-deny dom=[0-9]* zone=WORK dst=10\.0\.2\.100 proto=tcp port=80' "$LOG" \
  || fail "sec-audit did not record the RFC1918 fw-deny"

# 3. Real XFCE4 + Firefox ESR desktop auto-wired for live internet, RTC synced, clean stop.
grep -a -q 'alpine-xfce: live internet wired (sys-firewall=d[0-9]* sys-net=d[0-9]* slave=slirp)' "$LOG" \
  || fail "vm-xfce-desktop did not auto-wire sys-firewall -> sys-net"
grep -a -q 'HVOS_LIVE_NET_DESK_OK dns=nameserver 10\.0\.2\.3' "$LOG" \
  || fail "XFCE4 desktop did not render the live-net resolv.conf over the template /etc"
grep -a -q 'HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1' "$LOG" \
  || fail "XFCE4 desktop did not start with live networking"
grep -a -q 'vm-session-stop: stopped desktop session' "$LOG" \
  || fail "vm-session-stop did not tear the desktop session down"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "45.0"
