#!/usr/bin/env bash
# Card 45.4: Batch 45 end-to-end integration gate (`v3.6.0`). A single KVM q35 `-smp 4 -m 1536M`
# session (`HVOS_GUI_TEMPLATE=xfce` + `HVOS_SLIRP_EXT=1`) combines every Batch 45 capability in
# one boot:
#   1. `vm-live-net-test`: CMOS RTC wall-clock sync (`HVOS_RTC_OK`, `HVOS_LIVETEST_RTC_OK` >= 2026
#      epoch), live internet egress through `sys-firewall -> sys-net -> SLIRP` (`HVOS_LIVENET_OK`),
#      blocked port 22 + RFC1918 fail-closed (`fw-deny`), and air-gapped `[VAULT]`.
#   2. `vm-audio-tabs-test`: `[1: GUI]` XFCE4 + Firefox ESR desktop (`HVOS_REAL_XFCE_SESSION_OK`)
#      playing ALSA tone through `virtio-snd` (`HVOS_DESKTOP_AUDIO_GUEST_OK`), `[2: VAULT]` PCM
#      stream, `[3: DISP*]` `fbDOOM` ALSA route (`HVOS_DOOM_ALSA_ROUTE_OK`), tab-switch routing &
#      mute (`HVOS_AUDIO_TABS_OK`).
#   3. `vm-topbar-test`: live `NET`/`FW`/`VPN`/`USB`/`CRYPT`/`SND` top-bar badges
#      (`HVOS_TOPBAR_STATE_OK`), hotkeys & hitboxes for `VPN`, `SND`, `USB`, and `debian-13` tab
#      spawn (`HVOS_DEBIAN_GLIBC_OK`, `HVOS_TOPBAR_CTRL_OK`).
#   4. `vm-wg-debian-test`: fail-closed WireGuard kill-switch (`HVOS_WG_KILLSWITCH_GUEST_OK`,
#      `vpn-deny`), `debian-13` encrypted `persist0` state across `crypt-lock`/`crypt-unlock`
#      restart (`HVOS_DEBIAN_PERSIST_OK`), and authenticated ChaCha20-Poly1305 WireGuard UDP peer
#      egress (`HVOS_WG_PEER_OK`, `HVOS_WG_DEBIAN_OK`).
#   5. `sec-audit`, `hv-trace dump` (`HVOS_TRACE_OK`), clean `poweroff` (ACPI `S5` + `bye`),
#      `mem: free=` before == after, and zero `kind=7` (`TRACE_FAULT`) entries -> PASS: 45.4.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"

cargo xtask build-linux-guest >/dev/null 2>&1 || fail "build-linux-guest failed"
cargo xtask build-alpine-guest >/dev/null 2>&1 || fail "build-alpine-guest failed"
cargo xtask build-alpine-xfce >/dev/null || fail "build-alpine-xfce failed"
cargo xtask build-debian-trixie >/dev/null || fail "build-debian-trixie failed"
build_iso --dom0-shell

HVOS_GUI_TEMPLATE=xfce HVOS_ATTACH_DEBIAN=1 HVOS_SLIRP_EXT=1 cargo xtask test-qemu --image target/hvos.iso --name p454-e2e --kvm --timeout 1800 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-live-net-test\nsec-audit\nmem\nvm-audio-tabs-test\nmem\nvm-topbar-test\nsec-audit\nmem\nvm-wg-debian-test\nsec-audit\nhv-trace dump\nmem\npoweroff\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect '[host-audio] ac97' \
  --expect 'dom0> ' \
  --expect 'HVOS_LIVENET_OK' \
  --expect 'fw-deny dom=' \
  --expect 'HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1' \
  --expect 'HVOS_DESKTOP_AUDIO_GUEST_OK card=0 dev=/dev/snd/pcmC0D0p tool=aplay asound=1' \
  --expect 'HVOS_DOOM_ALSA_ROUTE_OK dev=/dev/snd/pcmC0D0p' \
  --expect 'HVOS_AUDIO_TABS_OK ' \
  --expect 'HVOS_TOPBAR_STATE_OK ' \
  --expect 'HVOS_DEBIAN_GLIBC_OK ' \
  --expect 'HVOS_TOPBAR_CTRL_OK ' \
  --expect 'vpn-up dom=' \
  --expect 'vpn-down dom=' \
  --expect 'usb-deny dom=' \
  --expect 'usb-attach dom=' \
  --expect 'usb-detach dom=' \
  --expect 'HVOS_WG_KILLSWITCH_GUEST_OK leaked=0' \
  --expect 'HVOS_DEBIAN_WRITE_OK ' \
  --expect 'HVOS_DEBIAN_PERSIST_OK home=ok dpkg=installed apt_cache=ok glibc=ok' \
  --expect 'HVOS_WG_PEER_OK seq=' \
  --expect 'HVOS_WG_DEBIAN_OK ' \
  --expect 'vpn-deny ' \
  --expect 'HVOS_TRACE_OK ' \
  --expect 'poweroff:' \
  --expect 'bye' \
  --not 'HVOS_LIVETEST_RTC_FAIL' --not 'HVOS_LIVETEST_GUI_HTTP_FAIL' \
  --not 'HVOS_LIVETEST_WORK_HTTP_FAIL' --not 'HVOS_LIVETEST_WORK_BLOCKED_PORT_FAIL' \
  --not 'HVOS_LIVETEST_WORK_BLOCKED_LAN_FAIL' --not 'HVOS_LIVETEST_VAULT_AIRGAP_FAIL' \
  --not 'HVOS_LIVE_NET_FALLBACK' --not 'HVOS_RTC_MISSING' \
  --not 'HVOS_DESKTOP_AUDIO_GUEST_FAIL' --not 'HVOS_REAL_XFCE_FAIL' \
  --not 'vm-audio-tabs-test:' --not 'vm-topbar-test:' --not 'vm-wg-debian-test:' \
  --not 'HVOS_WG_KILLSWITCH_GUEST_FAIL' --not 'HVOS_DEBIAN_WRITE_FAIL' \
  --not 'HVOS_DEBIAN_PERSIST_FAIL' --not 'HVOS_WG_PEER_FAIL' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Batch 45 end-to-end integration test failed"

LOG="target/qemu-test/p454-e2e.log"

# 1. Live internet egress + CMOS RTC wall-clock sync (45.0).
grep -a -q 'HVOS_LIVE_NET_OK dev=eth0 ip=10\.0\.2\.15 gw=10\.0\.2\.2 dns=10\.0\.2\.3' "$LOG" \
  || fail "guest eth0/resolv.conf was not auto-configured at 10.0.2.15"
grep -a -q 'HVOS_LIVE_NET_OK dev=eth0 ip=10\.0\.2\.16 gw=10\.0\.2\.2 dns=10\.0\.2\.3' "$LOG" \
  || fail "guest eth0/resolv.conf was not auto-configured at 10.0.2.16"
grep -a -q 'HVOS_LIVETEST_RTC_OK now=17[0-9]\{8\}' "$LOG" \
  || fail "guest wall clock was not synced from the CMOS RTC (>= 2026 epoch)"
grep -a -q 'HVOS_RTC_OK epoch=' "$LOG" \
  || fail "guest did not report hvos_rtc epoch sync"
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
grep -a -q 'fw-deny dom=[0-9]* zone=WORK dst=203\.0\.113\.10 proto=tcp port=22' "$LOG" \
  || fail "sec-audit did not record the blocked port 22 fw-deny"
grep -a -q 'fw-deny dom=[0-9]* zone=WORK dst=10\.0\.2\.100 proto=tcp port=80' "$LOG" \
  || fail "sec-audit did not record the RFC1918 fw-deny"

# 2. virtio-snd desktop audio routing across tabs (45.1).
grep -a -q 'HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1' "$LOG" \
  || fail "XFCE4 desktop did not start cleanly"
grep -a -q 'HVOS_DESKTOP_AUDIO_GUEST_OK card=0 dev=/dev/snd/pcmC0D0p tool=aplay asound=1' "$LOG" \
  || fail "[1: GUI] did not detect virtio-snd ALSA and play a tone through the default PCM"
grep -a -q 'HVOS_DOOM_ALSA_ROUTE_OK dev=/dev/snd/pcmC0D0p' "$LOG" \
  || fail "[3: DISP*] fbDOOM did not route audio through virtio-snd"
grep -a -q 'HVOS_AUDIO_TABS_OK gui=d[0-9]* vault=d[0-9]* disp=d[0-9]* tabs=[1-4] gui_frames=[1-9][0-9]* frames_played=[1-9][0-9]* muted_bg_bytes=[1-9][0-9]* px_gui=[0-9]* free=[0-9]*' "$LOG" \
  || fail "vm-audio-tabs-test did not report gui_frames/frames_played/muted_bg_bytes counters"

# 3. Interactive dom0 top-bar status badges & hotkeys/hitboxes (45.2).
grep -a -q 'HVOS_TOPBAR_STATE_OK badges="NET:DN FW:OFF VPN:DN USB:OFF CRYPT:LOCK" snd=ON bar_px=[1-9][0-9]*' "$LOG" \
  || fail "initial top-bar badge state did not render as expected"
grep -a -q 'HVOS_TOPBAR_CTRL_OK vpn=up->down snd=mute->on usb=disp_deny,work_ok,detach_ok deb_tab=d[0-9]* tabs=3 audit=[1-9][0-9]* free=[0-9]*->[0-9]*' "$LOG" \
  || fail "vm-topbar-test did not report all interactive transitions"

# 4. Real WireGuard UDP peer egress + kill-switch + debian-13 encrypted persist0 (45.3).
grep -a -q 'HVOS_WG_DEBIAN_OK sys_vpn=d[0-9]* sys_firewall=d[0-9]* sys_net=d[0-9]* peer=203\.0\.113\.2:[0-9]* wg_tx=[1-9][0-9]* wg_rx=[1-9][0-9]* kill_switched=[1-9][0-9]* leak_tx=0 audit_deny=[1-9][0-9]* persist=ok crypt=lock_unlock_ok free=[0-9]*->[0-9]*' "$LOG" \
  || fail "vm-wg-debian-test did not report expected WireGuard + persistence counters"

# 5. Clean poweroff (ACPI S5 + bye).
grep -a -q 'poweroff:' "$LOG" || fail "poweroff line missing"
grep -a -q -e '-> ACPI S5' "$LOG" || fail "poweroff did not reach ACPI S5"
grep -a -q 'bye' "$LOG" || fail "poweroff did not print bye"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "45.4"
