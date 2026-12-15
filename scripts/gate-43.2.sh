#!/usr/bin/env bash
# Card 43.2: unprivileged sys-vpn WireGuard ProxyVM + fail-closed kill-switch.
# A single KVM q35 session (`HVOS_SLIRP_EXT=1` moves SLIRP to non-RFC1918 203.0.113.0/24 so
# the external HTTP/DNS responders are genuine non-RFC1918 destinations, and a
# `hostfwd=udp:...:51820` rule mints the host UDP tunnel terminator) runs:
#   - `vpn-status` (down) / `vpn-up` / `vpn-status` (up) CLI lifecycle
#   - `sys-vpn-test`: WORK HTTP/DNS egress tunneled through sys-vpn -> sys-firewall -> sys-net
#     (`vpn-up`), then `vpn-down` fail-closed kill-switch drops VPN-routed egress before it can
#     reach sys-firewall/sys-net and audits every blocked leak to sec-audit (op_code=0x4302),
#     then `vpn-up` restores tunnel egress cleanly.
#   - `sys-vpn-restart` destroy/respawn, `vpn-down` final teardown
#   - `sec-audit` decodes the `vpn-deny ...` kill-switch denials, `mem: free=` before == after,
#     and zero `kind=7` (TRACE_FAULT) entries -> PASS: 43.2.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
build_iso --dom0-shell

HVOS_SLIRP_EXT=1 cargo xtask test-qemu --image target/hvos.iso --name p432-vpn --kvm --timeout 300 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1024M \
  --input '\r\r\rmem\nvpn-status\nsys-vpn-test\nvpn-up\nvpn-status\nsys-vpn-restart\nvpn-down\nvpn-status\nsec-audit\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'vpn-status: down (kill-switch engaged)' \
  --expect 'HVOS_VPN_OK' \
  --expect 'vpn-up: sys-vpn d' \
  --expect 'vpn-status: up (sys-vpn d' \
  --expect 'sys-vpn-restart: old=d' \
  --expect 'vpn-down: sys-vpn d' \
  --expect 'vpn-status: down (kill-switch engaged)' \
  --expect 'vpn-deny dom=' \
  --expect bye \
  --not 'HVOS_VPN_FAIL' --not 'sys-vpn-test: ' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "sys-vpn tunnel + kill-switch test failed"

LOG="target/qemu-test/p432-vpn.log"
grep -a -q 'HVOS_VPN_OK .*tunneled=' "$LOG" \
  || fail "sys-vpn tunneled egress not reported"
grep -a -q 'HVOS_VPN_OK .*kill_switched=' "$LOG" \
  || fail "sys-vpn kill-switch did not drop VPN-routed egress"

# Zero cleartext reached sys-net while the tunnel was down: the kill-switch count is non-zero,
# and a `vpn-deny` entry reached the kernel audit ring.
KILLSW=$(grep -a -o 'kill_switched=[0-9]*' "$LOG" | head -1 | sed 's/.*=//')
[ -n "$KILLSW" ] && [ "$KILLSW" -gt 0 ] || fail "kill-switch reported zero dropped frames"
grep -a -q 'vpn-deny dom=' "$LOG" || fail "kill-switch leak not audited to sec-audit"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "43.2"
