#!/usr/bin/env bash
# Card 43.1: unprivileged sys-firewall egress compartment + default-deny per-zone policy.
# A single KVM q35 session (`HVOS_SLIRP_EXT=1` moves SLIRP to non-RFC1918 203.0.113.0/24 so
# external HTTP/DNS responders are genuine non-RFC1918 destinations) runs:
#   - `fw-rule list` / `add` / `del` CLI smoke checks
#   - `sys-firewall-test`: WORK HTTP + DNS (TCP/UDP 53) through sys-firewall -> sys-net,
#     DISP blocked TCP/22 + RFC1918 10.0.2.100 probe dropped and audited to sec-audit,
#     `fw-rule add` permits the previously blocked port, `fw-rule reset` restores default-deny,
#     VAULT stays air-gapped, and both unprivileged compartment domains tear down cleanly.
#   - `sec-audit` decodes the firewall denials (`fw-deny ...`), `mem: free=` before == after,
#     and zero `kind=7` (TRACE_FAULT) entries -> PASS: 43.1.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
build_iso --dom0-shell

HVOS_SLIRP_EXT=1 cargo xtask test-qemu --image target/hvos.iso --name p431-fw --kvm --timeout 300 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1024M \
  --input '\r\r\rmem\nsys-firewall-restart\nsys-firewall-restart\nvm-session-stop\nfw-rule list\nfw-rule add dev deny tcp 192.168.5.0/24 23\nfw-rule del 46\nsys-firewall-test\nsec-audit\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'sys-firewall-restart: old=d0 new=d2' \
  --expect 'sys-firewall-restart: old=d2 new=d3' \
  --expect 'vm-session-stop: stopped sys-firewall' \
  --expect 'fw-rule: 45 rules (default-deny)' \
  --expect 'fw-rule: added' \
  --expect 'fw-rule: deleted #46' \
  --expect 'HVOS_FW_WORK_HTTP_OK' \
  --expect 'HVOS_FW_WORK_DNS_OK' \
  --expect 'HVOS_FW_WORK_DNS_UDP_OK' \
  --expect 'HVOS_FW_DISP_BLOCKED_PORT_OK' \
  --expect 'HVOS_FW_DISP_BLOCKED_LAN_OK' \
  --expect 'HVOS_FW_DISP_ALLOWED_PORT_OK' \
  --expect 'fw-rule: reset to default-deny zone policy' \
  --expect 'HVOS_FW_DISP_RESET_DENY_OK' \
  --expect 'HVOS_FW_VAULT_AIRGAP_OK' \
  --expect 'HVOS_FIREWALL_OK' \
  --expect 'fw-deny dom=' \
  --expect 'zone=DISP dst=203.0.113.10 proto=tcp port=22' \
  --expect 'zone=DISP dst=10.0.2.100 proto=tcp port=80' \
  --expect 'zone=VAULT dst=203.0.113.10 proto=tcp port=80' \
  --expect bye \
  --not 'HVOS_FW_GUEST_FAIL' --not 'HVOS_FW_FAIL' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "sys-firewall egress compartment test failed"

LOG="target/qemu-test/p431-fw.log"
grep -a -q 'HVOS_FIREWALL_OK .*relay_failed=0' "$LOG" \
  || fail "sys-firewall relay reported a failed relay"
grep -a -q 'fw-rule: 45 rules (default-deny)' "$LOG" \
  || fail "default fw-rule table was not seeded"
grep -a -q 'fw-rule: added' "$LOG" && grep -a -q 'fw-rule: reset to default-deny' "$LOG" \
  || fail "fw-rule add/reset did not run"
grep -a -q 'zone=DISP dst=203.0.113.10 proto=tcp port=22' "$LOG" \
  || fail "blocked DISP port was not audited"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "43.1"
