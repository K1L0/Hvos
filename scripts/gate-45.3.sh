#!/usr/bin/env bash
# Card 45.3: Real WireGuard UDP peer egress & `debian-13` persistent `apt`/`dpkg` workflow over
# encrypted `persist0`.
#
# A single KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=debian HVOS_SLIRP_EXT=1`) runs
# `vm-wg-debian-test` followed by `sec-audit`, `hv-trace dump`, and `mem`:
#   1. With `vpn-down` (default fail-closed kill-switch), egress from the routed `debian-13` AppVM
#      fails closed (`HVOS_WG_KILLSWITCH_GUEST_OK leaked=0`), zero frames reach `sys-net`
#      (`leak_tx=0`), and `vpn-deny` is recorded in `sec-audit`.
#   2. With encrypted `persist0` unlocked (`crypt-unlock`), `debian-13` writes persistent `/home`
#      artifacts, `/var/cache/apt/archives` package archive, and `dpkg` status (`HVOS_DEBIAN_WRITE_OK`).
#   3. After `crypt-lock` (zeroize + raw ciphertext scan confirms zero plaintext leak) ->
#      `crypt-unlock` -> `vpn-up`, restarting `debian-13` verifies persisted `/home` + `dpkg` +
#      `apt` cache + `glibc` (`HVOS_DEBIAN_PERSIST_OK`) and round-trips authenticated
#      ChaCha20-Poly1305 WireGuard UDP peer datagrams through
#      `sys-vpn -> sys-firewall -> sys-net -> SLIRP -> host UdpTunnelTerminator`
#      (`HVOS_WG_PEER_OK`).
#   4. Clean teardown with `HVOS_WG_DEBIAN_OK`, `mem: free=` before == after, and zero `kind=7`
#      (`TRACE_FAULT`) entries -> PASS: 45.3.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-debian-trixie >/dev/null || fail "failed to prepare debian-13 rootfs"

build_iso --dom0-shell

HVOS_GUI_TEMPLATE=debian HVOS_SLIRP_EXT=1 cargo xtask test-qemu --image target/hvos.iso --name p453-e2e --kvm --timeout 600 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-wg-debian-test\nsec-audit\nhv-trace dump\nmem\nquit\n' \
  --expect 'dom0> ' \
  --expect 'HVOS_DEBIAN_GLIBC_OK ' \
  --expect 'HVOS_LIVE_NET_OK ' \
  --expect 'HVOS_WG_KILLSWITCH_GUEST_OK leaked=0' \
  --expect 'HVOS_DEBIAN_WRITE_OK ' \
  --expect 'HVOS_DEBIAN_PERSIST_OK home=ok dpkg=installed apt_cache=ok glibc=ok' \
  --expect 'HVOS_WG_PEER_OK seq=' \
  --expect 'HVOS_WG_DEBIAN_OK ' \
  --expect 'vpn-deny ' \
  --expect 'vpn-up dom=' \
  --expect 'vpn-down dom=' \
  --expect 'HVOS_TRACE_OK ' \
  --expect 'bye' \
  --not 'vm-wg-debian-test:' \
  --not 'HVOS_WG_KILLSWITCH_GUEST_FAIL' \
  --not 'HVOS_DEBIAN_WRITE_FAIL' \
  --not 'HVOS_DEBIAN_PERSIST_FAIL' \
  --not 'HVOS_WG_PEER_FAIL' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "WireGuard UDP peer + debian-13 persistent workflow gate failed"

LOG="target/qemu-test/p453-e2e.log"

grep -a -q 'HVOS_WG_DEBIAN_OK sys_vpn=d[0-9]* sys_firewall=d[0-9]* sys_net=d[0-9]* peer=203\.0\.113\.2:[0-9]* wg_tx=[1-9][0-9]* wg_rx=[1-9][0-9]* kill_switched=[1-9][0-9]* leak_tx=0 audit_deny=[1-9][0-9]* persist=ok crypt=lock_unlock_ok free=[0-9]*->[0-9]*' "$LOG" \
  || fail "vm-wg-debian-test did not report expected WireGuard + persistence counters"

mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "45.3"
