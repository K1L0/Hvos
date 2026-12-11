#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi -p linux-boot -p vlapic -p virtio-modern -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
debugfs -R "stat /usr/share/themes/CyberDruid/openbox-3/themerc" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing CyberDruid themerc"
debugfs -R "stat /root/.config/openbox/menu.xml" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing Openbox menu.xml"
debugfs -R "stat /var/cache/fontconfig/CACHEDIR.TAG" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing /var/cache/fontconfig/CACHEDIR.TAG"
build_iso --dom0-shell
mkdir -p target/qemu-test
rm -f target/qemu-test/nvme-34.2.img target/qemu-test/nvme-34.3.img
truncate -s 280M target/qemu-test/nvme-34.2.img
truncate -s 280M target/qemu-test/nvme-34.3.img

run_one() {
  local p="$1"
  local common=(--image target/hvos.iso --name "$p" --kvm --timeout 340 --not "KERNEL PANIC" --not UNHANDLED --not "[exc] #")
  case "$p" in
    p330)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --input '\r\r\rmem\nvm-snd-probe-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_VIRTIO_SND_PROBE_OK --expect HVOS_VIRTIO_SND_HOST_OK --expect bye \
        --not HVOS_VIRTIO_SND_PROBE_FAIL
      ;;
    p331)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --input '\r\r\rmem\nvm-snd-pcm-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_VIRTIO_SND_PCM_GUEST_OK --expect HVOS_VIRTIO_SND_PCM_OK --expect bye \
        --not HVOS_VIRTIO_SND_PCM_GUEST_FAIL
      ;;
    p332)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-snd-alsa-test\nmem\nquit\n' \
        --expect '[host-audio] ac97' --expect 'dom0> ' \
        --expect HVOS_VIRTIO_SND_ALSA_GUEST_OK --expect HVOS_VIRTIO_SND_ALSA_OK --expect bye \
        --not HVOS_VIRTIO_SND_ALSA_GUEST_FAIL
      ;;
    p333)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-audio-test\nmem\nquit\n' \
        --expect '[host-audio] ac97' --expect 'dom0> ' \
        --expect HVOS_REAL_DOOM_WAD_OK --expect HVOS_REAL_DOOM_AUDIO_ENABLED \
        --expect HVOS_DOOM_AUDIO_OK --expect bye \
        --not HVOS_FBDOOM_FAIL
      ;;
    p340)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-theme-hud-test\nmem\nquit\n' \
        --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
        --expect HVOS_CYBER_DRUID_THEME_OK --expect HVOS_REAL_XORG_SESSION_OK \
        --expect HVOS_CYBER_DRUID_HUD_OK --expect bye \
        --not HVOS_REAL_XORG_FAIL --not HVOS_XORG_OPENBOX_FAIL
      ;;
    p341)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-perf-bench\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_PERF_RDTSC_OK \
        --expect HVOS_PERF_SHIFT_OK --expect HVOS_PERF_OPT_OK --expect bye \
        --not HVOS_PERF_SHIFT_FAIL --not HVOS_PERF_BENCH_FAIL
      ;;
    p342)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-34.2.img,if=none,id=nvme0,format=raw" \
        --qemu-arg -device --qemu-arg "nvme,drive=nvme0,serial=hvos342" \
        --input '\r\r\rmem\nvm-qol-test\nmem\nquit\n' \
        --expect 'dom0> ' \
        --expect '[sec-audit] seq=' --expect '[sec-audit] allow' \
        --expect HVOS_QOL_HOME_WRITE_OK --expect HVOS_QOL_HOME_PERSIST_OK \
        --expect HVOS_WORKSTATION_QOL_OK --expect bye \
        --not HVOS_QOL_HOME_PERSIST_FAIL
      ;;
    p343)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-34.3.img,if=none,id=nvme0,format=raw" \
        --qemu-arg -device --qemu-arg "nvme,drive=nvme0,serial=hvos343" \
        --input '\r\r\rmem\nvm-alpine-desktop --showcase-test\nmem\nquit\n' \
        --expect '[host-blk] gui-rootfs ro' --expect '[host-audio] ac97' --expect 'dom0> ' \
        --expect '[sec-audit] seq=' --expect '[sec-audit] allow' \
        --expect HVOS_SHOWCASE_WORKSTATION_OK --expect bye \
        --not HVOS_REAL_XORG_FAIL --not HVOS_XORG_OPENBOX_FAIL --not HVOS_FBDOOM_FAIL
      ;;
  esac
}
export -f run_one

# Run lighter gates in parallel (-P 3) and heavy multi-VM / live audio gates with dedicated CPU headroom.
printf '%s\n' p330 p331 p332 p340 p341 p342 \
  | xargs -d '\n' -P 3 -I {} bash -c 'run_one "$1"' _ {} \
  || fail "Batch 33-34 parallel regression failed"
printf '%s\n' p333 p343 \
  | xargs -d '\n' -P 1 -I {} bash -c 'run_one "$1"' _ {} \
  || fail "Batch 33-34 workstation/audio regression failed"

rm -f target/qemu-test/nvme-34.2.img target/qemu-test/nvme-34.3.img

for p in p330 p331 p332 p333 p340 p341 p342 p343; do
  mapfile -t M < <(sed -n '/dom0> /,$p' "target/qemu-test/$p.log" | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
  [ "${#M[@]}" -ge 2 ] || fail "$p: expected two mem lines"
  [ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "$p: frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
done
for m in HVOS_CYBER_DRUID_THEME_OK HVOS_REAL_XORG_SESSION_OK HVOS_REAL_DOOM_WAD_OK HVOS_REAL_DOOM_AUDIO_ENABLED; do
  grep -q "$m" target/qemu-test/p343.log || fail "p343: missing concurrent guest marker: $m"
done
pass "34.4"
