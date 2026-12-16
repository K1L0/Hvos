#!/usr/bin/env bash
# Card 45.1: Desktop audio routing (`virtio-snd` -> ALSA/XFCE4 & Doom).
# A single KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=xfce`, so `xfce-rootfs.ext4`
# is the attached template, with `-audiodev none` headless dummy host audio) runs
# `vm-audio-tabs-test`:
#   1. `[1: GUI]` (`alpine-xfce` live desktop, `hvos_gui=xfce hvos_gui_live=1`, `SND_ATTACH`)
#      detects the `virtio-snd` ALSA playback device (`/dev/snd/pcmC0D0p`, card 0
#      "VirtIO SoundCard") + the template's `/etc/asound.conf` (default -> virtio-snd), plays a
#      deterministic 440 Hz 48 kHz S16_LE tone through the DEFAULT PCM with `aplay`
#      (`HVOS_DESKTOP_AUDIO_GUEST_OK`), and the host `virtio-snd` playback counters advance
#      (`HostAudioStats.focused_bytes > 0`, `SndStats.total_tx_frames > 0`).
#   2. `[2: VAULT]` streams PCM continuously (`/bin/hvos-snd-test --loop`) and `[3: DISP*]` runs
#      live `fbDOOM` (`HVOS_DOOM_ALSA_ROUTE_OK`); `Ctrl+1..3` tab switches keep the compositor and
#      `SND_PUMP` non-blocking (zero underrun hangs), the focused tab routes to host AC97 while
#      the background tab's PCM is discarded (`muted_bg_bytes` grows), and the global mixer
#      mute/unmute (`AUDIO_MIX_OP = 16`) freezes/resumes playback (`HVOS_AUDIO_TABS_OK`).
# Asserts all HVOS markers, `mem: free=` before == after, and zero `kind=7` (TRACE_FAULT)
# entries -> PASS: 45.1.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"

# Refresh the guest /init (new hvos_snd_stream_loop arm + hvos_gui=xfce ALSA probe + hvos_gui=doom
# ALSA route), the Alpine rootfs (injects /bin/hvos-snd-test), the XFCE template (idempotent ALSA
# check), then build the release ISO with the dom0 shell.
cargo xtask build-linux-guest >/dev/null 2>&1 || fail "build-linux-guest failed"
cargo xtask build-alpine-guest >/dev/null 2>&1 || fail "build-alpine-guest failed"
cargo xtask build-alpine-xfce || fail "build-alpine-xfce failed"
build_iso --dom0-shell

HVOS_GUI_TEMPLATE=xfce cargo xtask test-qemu --image target/hvos.iso --name p451-e2e --kvm --timeout 1500 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-audio-tabs-test\nhv-trace dump\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect '[host-audio] ac97' \
  --expect 'dom0> ' \
  --expect 'HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1' \
  --expect 'HVOS_DESKTOP_AUDIO_GUEST_OK card=0 dev=/dev/snd/pcmC0D0p tool=aplay asound=1' \
  --expect 'HVOS_DOOM_ALSA_ROUTE_OK dev=/dev/snd/pcmC0D0p' \
  --expect 'HVOS_AUDIO_TABS_OK ' \
  --expect 'bye' \
  --not 'HVOS_DESKTOP_AUDIO_GUEST_FAIL' \
  --not 'HVOS_REAL_XFCE_FAIL' \
  --not 'vm-audio-tabs-test:' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "desktop audio routing gate failed"

LOG="target/qemu-test/p451-e2e.log"

# 1. Guest ALSA playback probe in [1: GUI]: virtio-snd ALSA device detected + default PCM tone played.
grep -a -q 'HVOS_DESKTOP_AUDIO_GUEST_OK card=0 dev=/dev/snd/pcmC0D0p tool=aplay asound=1' "$LOG" \
  || fail "[1: GUI] did not detect virtio-snd ALSA and play a tone through the default PCM"
grep -a -q 'HVOS_DOOM_ALSA_ROUTE_OK dev=/dev/snd/pcmC0D0p' "$LOG" \
  || fail "[3: DISP*] fbDOOM did not route audio through virtio-snd"

# 2. Host virtio-snd playback counters advanced, tab-switch routing + mute/unmute verified.
grep -a -q 'HVOS_AUDIO_TABS_OK gui=d[0-9]* vault=d[0-9]* disp=d[0-9]* tabs=[1-4] gui_frames=[1-9][0-9]* frames_played=[1-9][0-9]* muted_bg_bytes=[1-9][0-9]* px_gui=[0-9]* free=[0-9]*' "$LOG" \
  || fail "vm-audio-tabs-test did not report gui_frames/frames_played/muted_bg_bytes counters"

# 3. Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# 4. Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "45.1"
