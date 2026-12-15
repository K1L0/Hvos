#!/usr/bin/env bash
# Card 43.3: Batch 43 end-to-end integration gate (`v3.4.0`). A single KVM q35 `-smp 4 -m 1536M`
# session (`HVOS_GUI_TEMPLATE=xfce` + `HVOS_SLIRP_EXT=1`) exercises the full Batch 43 stack:
#   1. TSC fast path: `xfce-desktop-test` boots the XFCE4 template with `current_clocksource == tsc`
#      and `vm-xfce-desktop` detach/resume (`hv-trace clear` + `vm-attach --ticks 200` + `hv-trace
#      stats`) keeps the idle CPU 0 exit delta bounded, then `vm-session-stop` tears the desktop down.
#   2. `sys-firewall`: `fw-rule list/add/del`, then `sys-firewall-test` proves allowed WORK HTTP/DNS
#      through `sys-firewall -> sys-net`, audited DISP blocked-port + RFC1918 `fw-deny` drops,
#      dynamic allow/reset, and `[VAULT]` air-gap.
#   3. `sys-vpn` kill-switch: `vpn-status` down -> `sys-vpn-test` (WORK HTTP/DNS tunneled through
#      `AppVM -> sys-vpn -> sys-firewall -> sys-net` with `vpn-up`, `vpn-down` fails closed with
#      zero cleartext egress and `vpn-deny` audit entries, `vpn-up` restores egress) -> CLI
#      `vpn-up`/`vpn-status`/`sys-vpn-restart`/`vpn-down` teardown lifecycle.
# Asserts all HVOS markers, `mem: free=` before == after, and zero `kind=7` (TRACE_FAULT) entries
# -> PASS: 43.3.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-xfce || fail "build-alpine-xfce failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
build_iso --dom0-shell

HVOS_GUI_TEMPLATE=xfce HVOS_SLIRP_EXT=1 cargo xtask test-qemu --image target/hvos.iso --name p433-e2e --kvm --timeout 1200 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nhv-trace clear\nxfce-desktop-test\nmem\nvm-xfce-desktop --ticks 1500\nhv-trace clear\nvm-attach --ticks 200\nhv-trace stats\nmem\nvm-session-stop\nmem\nfw-rule list\nfw-rule add dev deny tcp 192.168.5.0/24 23\nfw-rule del 46\nsys-firewall-test\nsec-audit\nvpn-status\nsys-vpn-test\nsec-audit\nvpn-up\nvpn-status\nsys-vpn-restart\nvpn-down\nvpn-status\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect 'dom0> ' \
  --expect HVOS_REAL_XFCE_SESSION_OK \
  --expect HVOS_XFCE_DESKTOP_OK \
  --expect 'HVOS_GUEST_CLOCKSOURCE_OK current=tsc' \
  --expect 'desktop: detached to dom0>' \
  --expect HVOS_TRACE_OK \
  --expect 'fw-rule: 45 rules (default-deny)' \
  --expect 'fw-rule: added' \
  --expect 'fw-rule: deleted #46' \
  --expect HVOS_FW_WORK_HTTP_OK \
  --expect HVOS_FW_WORK_DNS_OK \
  --expect HVOS_FW_WORK_DNS_UDP_OK \
  --expect HVOS_FW_DISP_BLOCKED_PORT_OK \
  --expect HVOS_FW_DISP_BLOCKED_LAN_OK \
  --expect HVOS_FW_DISP_ALLOWED_PORT_OK \
  --expect HVOS_FW_DISP_RESET_DENY_OK \
  --expect HVOS_FW_VAULT_AIRGAP_OK \
  --expect HVOS_FIREWALL_OK \
  --expect 'fw-deny dom=' \
  --expect 'zone=DISP dst=203.0.113.10 proto=tcp port=22' \
  --expect 'zone=DISP dst=10.0.2.100 proto=tcp port=80' \
  --expect 'zone=VAULT dst=203.0.113.10 proto=tcp port=80' \
  --expect 'vpn-status: down (kill-switch engaged)' \
  --expect HVOS_VPN_OK \
  --expect 'vpn-deny dom=' \
  --expect 'vpn-up: sys-vpn d' \
  --expect 'vpn-status: up (sys-vpn d' \
  --expect 'sys-vpn-restart: old=d' \
  --expect 'vpn-down: sys-vpn d' \
  --expect 'vpn-status: down (kill-switch engaged)' \
  --expect bye \
  --not HVOS_REAL_XFCE_FAIL --not HVOS_XFCE_DESKTOP_FAIL --not HVOS_DESKTOP_DETACH_FAIL \
  --not HVOS_GUEST_CLOCKSOURCE_FAIL \
  --not HVOS_FW_FAIL --not HVOS_VPN_FAIL --not 'sys-vpn-test: ' --not 'sys-firewall-test: ' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 43 end-to-end integration test failed"

LOG="target/qemu-test/p433-e2e.log"

# 1. TSC clocksource + low idle exit rate (card 43.0 invariant).
grep -a -q 'HVOS_GUEST_CLOCKSOURCE_OK current=tsc ' "$LOG" \
  || fail "guest did not select the tsc clocksource"
grep -a -q 'clocksource: Switched to clocksource tsc' "$LOG" \
  || fail "Linux guest did not switch to clocksource tsc"
if grep -a -q 'clocksource: Switched to clocksource acpi_pm' "$LOG"; then
  fail "guest fell back to acpi_pm clocksource"
fi
CPU0_TOTAL="$(awk '/dom0> hv-trace stats/{f=1} f && /\[trace\] CPU 0:/ { if (match($0, /total=[0-9]+/)) { print substr($0, RSTART+6, RLENGTH-6); exit } }' "$LOG")"
[ -n "$CPU0_TOTAL" ] || fail "missing CPU 0 trace stats"
IDLE_LIMIT=60000
[ "$CPU0_TOTAL" -le "$IDLE_LIMIT" ] \
  || fail "idle CPU 0 trace delta too high: $CPU0_TOTAL (limit $IDLE_LIMIT over 200 ticks)"

# 2. sys-firewall enforcement + audited drops + VAULT air-gap.
grep -a -q 'fw-rule: 45 rules (default-deny)' "$LOG" \
  || fail "default fw-rule table was not seeded"
grep -a -q 'fw-rule: added' "$LOG" && grep -a -q 'fw-rule: reset to default-deny' "$LOG" \
  || fail "fw-rule add/reset did not run"
grep -a -q 'HVOS_FIREWALL_OK .*relay_failed=0' "$LOG" \
  || fail "sys-firewall relay reported a failed relay"
grep -a -q 'zone=DISP dst=203.0.113.10 proto=tcp port=22' "$LOG" \
  || fail "blocked DISP port was not audited"
grep -a -q 'zone=DISP dst=10.0.2.100 proto=tcp port=80' "$LOG" \
  || fail "blocked DISP RFC1918 probe was not audited"
grep -a -q 'zone=VAULT dst=203.0.113.10 proto=tcp port=80' "$LOG" \
  || fail "VAULT air-gap egress attempt was not audited"

# 3. sys-vpn tunnel + fail-closed kill-switch.
grep -a -q 'HVOS_VPN_OK .*tunneled=' "$LOG" \
  || fail "sys-vpn tunneled egress not reported"
grep -a -q 'HVOS_VPN_OK .*kill_switched=' "$LOG" \
  || fail "sys-vpn kill-switch did not drop VPN-routed egress"
KILLSW=$(awk 'match($0, /kill_switched=[0-9]+/) { print substr($0, RSTART+14, RLENGTH-14); exit }' "$LOG")
[ -n "$KILLSW" ] && [ "$KILLSW" -gt 0 ] || fail "kill-switch reported zero dropped frames"
grep -a -q 'vpn-deny dom=' "$LOG" || fail "kill-switch leak not audited to sec-audit"
# Only the two kill-switch-free WORK runs (sys-firewall-test + sys-vpn-test phase 1) may report
# successful cleartext fetch; the vpn-down phase must fail closed.
HTTP_OK=$(grep -a -c 'HVOS_FW_WORK_HTTP_OK' "$LOG" || true)
[ "$HTTP_OK" -eq 2 ] || fail "expected exactly 2 allowed WORK HTTP runs, got $HTTP_OK"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "43.3"
