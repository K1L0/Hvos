#!/usr/bin/env bash
# Card 42.2: full XFCE4 + Firefox ESR desktop template (`alpine-xfce`) + live host audio.
# A single KVM session runs with `HVOS_GUI_TEMPLATE=xfce`, so the read-only `gui0` slot carries
# `xfce-rootfs.ext4` instead of the fast `gui-rootfs.ext4`. `dom0> xfce-desktop-test` boots
# [GUI] (512 MiB, 2 vCPUs, SND_ATTACH, hvos_gui=xfce) whose guest chroots into the image,
# starts dbus + Xorg :0 + startxfce4, verifies xfce4-session/xfce4-panel/xfwm4/firefox-esr and
# prints HVOS_REAL_XFCE_SESSION_OK; dom0 asserts non-zero scanout frames, tears down with
# mem: free= before == after and prints HVOS_XFCE_DESKTOP_OK. The same session then lists the
# `alpine-xfce` (id=3) template, launches `vm-xfce-desktop --ticks 10` (detach path) and
# `vm-session-stop`s it -> PASS: 42.2.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-xfce || fail "build-alpine-xfce failed"
# Keep the fast openbox template cached so later gates stay untouched/fast.
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"

# The XFCE template must carry the full desktop, the Firefox ESR binary, and the hvOS configs.
for f in \
  /usr/bin/Xorg \
  /usr/bin/dbus-daemon \
  /usr/bin/dbus-launch \
  /usr/bin/startxfce4 \
  /usr/bin/xfce4-session \
  /usr/bin/xfce4-panel \
  /usr/bin/xfwm4 \
  /usr/bin/xfdesktop \
  /usr/bin/xfce4-terminal \
  /usr/bin/thunar \
  /usr/bin/firefox-esr \
  /etc/xorg-hvos.conf \
  /etc/asound.conf \
  /etc/hvos/hvos-xfce-skel/.config/xfce4/xfconf/xfce-perchannel-xml/xfwm4.xml \
  /etc/hvos/hvos-xfce-skel/Desktop/firefox-esr.desktop; do
  debugfs -R "stat $f" target/alpine-xfce/xfce-rootfs.ext4 2>&1 | grep -q "Inode:" \
    || fail "xfce-rootfs.ext4 missing $f (run: cargo xtask build-alpine-xfce --force)"
done
# Compositing must stay disabled for the dirty-rect virtio-gpu fast path (card 42.1).
debugfs -R "dump /etc/hvos/hvos-xfce-skel/.config/xfce4/xfconf/xfce-perchannel-xml/xfwm4.xml /tmp/gate-42.2-xfwm4.xml" \
  target/alpine-xfce/xfce-rootfs.ext4 >/dev/null 2>&1
grep -q 'name="use_compositing" type="bool" value="false"' /tmp/gate-42.2-xfwm4.xml \
  || fail "xfwm4.xml does not disable compositing"
rm -f /tmp/gate-42.2-xfwm4.xml

build_iso --dom0-shell

HVOS_GUI_TEMPLATE=xfce cargo xtask test-qemu --image target/hvos.iso --name p422-xfce --kvm --timeout 600 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nxfce-desktop-test\nmem\nvm-template list\nvm-xfce-desktop --ticks 10\nvm-session-stop\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect 'dom0> ' \
  --expect HVOS_REAL_XFCE_SESSION_OK \
  --expect HVOS_XFCE_DESKTOP_OK \
  --expect 'alpine-xfce' \
  --expect 'desktop: detached to dom0>' \
  --expect bye \
  --not HVOS_REAL_XFCE_FAIL --not HVOS_XFCE_DESKTOP_FAIL --not HVOS_DESKTOP_DETACH_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "XFCE4 + Firefox ESR desktop template test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p422-xfce.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`; matching the literal word
# would also match help text such as "zero TRACE_FAULT").
FAULT_COUNT=$(grep -a -c 'kind=7' target/qemu-test/p422-xfce.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "42.2"
