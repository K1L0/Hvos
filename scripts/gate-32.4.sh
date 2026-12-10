#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi -p linux-boot -p vlapic -p virtio-modern -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
debugfs -R "stat /usr/bin/Xorg" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing /usr/bin/Xorg"
debugfs -R "stat /usr/bin/fbdoom" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
  || fail "target/alpine-gui/gui-rootfs.ext4 missing /usr/bin/fbdoom"
build_iso --dom0-shell
mkdir -p target/qemu-test
truncate -s 280M target/qemu-test/nvme-31.3.img
truncate -s 280M target/qemu-test/nvme-32.3.img

run_one() {
  local p="$1"
  local common=(--image target/hvos.iso --name "$p" --kvm --timeout 340 --not "KERNEL PANIC" --not UNHANDLED --not "[exc] #")
  case "$p" in
    p310)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --input '\r\r\rmem\nvm-madt-smp-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_GUEST_MADT_SMP_OK --expect 'madt_lapics=2' --expect bye
      ;;
    p311)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --input '\r\r\rmem\nvm-guest-ipi-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_GUEST_IPI_OK --expect 'ap_cnt=1' --expect 'ipi_cnt=1' --expect bye
      ;;
    p312)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-alpine-smp-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect 'HVOS_LINUX_SMP_OK nproc=2' --expect HVOS_ALPINE_SMP_TAB_OK --expect bye \
        --not HVOS_LINUX_SMP_FAIL
      ;;
    p313)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-31.3.img,format=raw,if=none,id=nvme0" \
        --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
        --input '\r\r\rmem\nvm-alpine-desktop --smp-test\nmem\nquit\n' \
        --expect '[nvme]' --expect 'dom0> ' --expect HVOS_GUI_SMP_WORKSTATION_OK --expect bye \
        --not HVOS_GUI_SMP_WS_FAIL --not HVOS_GUI_WS_FAIL --not HVOS_FBDOOM_FAIL
      ;;
    p320)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-gui-disk-test\nmem\nquit\n' \
        --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
        --expect HVOS_GUI_ROOTFS_MOUNT_OK --expect HVOS_GUI_DISK_TAB_OK --expect bye \
        --not HVOS_GUI_ROOTFS_MOUNT_FAIL
      ;;
    p321)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-real-xorg-test\nmem\nquit\n' \
        --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
        --expect HVOS_REAL_XORG_SESSION_OK --expect HVOS_REAL_XORG_TAB_OK --expect bye \
        --not HVOS_REAL_XORG_FAIL --not HVOS_XORG_OPENBOX_FAIL
      ;;
    p322)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-real-doom-test\nmem\nquit\n' \
        --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
        --expect HVOS_REAL_DOOM_WAD_OK --expect HVOS_REAL_DOOM_TAB_OK --expect bye \
        --not HVOS_FBDOOM_FAIL
      ;;
    p323)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-32.3.img,format=raw,if=none,id=nvme0" \
        --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
        --input '\r\r\rmem\nvm-alpine-desktop --apps-test\nmem\nquit\n' \
        --expect '[nvme]' --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
        --expect HVOS_REAL_APPS_WORKSTATION_OK --expect bye \
        --not HVOS_REAL_XORG_FAIL --not HVOS_GUI_WS_FAIL --not HVOS_FBDOOM_FAIL
      ;;
  esac
}
export -f run_one

# Run lighter gates in parallel (-P 3) and heavy 3-VM workstation gates with dedicated CPU headroom.
printf '%s\n' p310 p311 p312 p320 p321 p322 \
  | xargs -d '\n' -P 3 -I {} bash -c 'run_one "$1"' _ {} \
  || fail "Batch 31-32 parallel regression failed"
printf '%s\n' p313 p323 \
  | xargs -d '\n' -P 1 -I {} bash -c 'run_one "$1"' _ {} \
  || fail "Batch 31-32 workstation regression failed"

for tok in HVOS_XORG_OPENBOX_OK HVOS_GUI_SMP_NPROC_OK HVOS_GUI_WS_VAULT_AIRGAP_OK HVOS_FBDOOM_OK HVOS_FBDOOM_INPUT_OK; do
  grep -q "$tok" target/qemu-test/p313.log || fail "missing marker $tok in p313.log"
done
for tok in HVOS_REAL_XORG_SESSION_OK HVOS_GUI_WS_VAULT_AIRGAP_OK HVOS_REAL_DOOM_WAD_OK; do
  grep -q "$tok" target/qemu-test/p323.log || fail "missing marker $tok in p323.log"
done

for p in p310 p311 p312 p313 p320 p321 p322 p323; do
  mapfile -t M < <(sed -n '/dom0> /,$p' "target/qemu-test/${p}.log" | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
  [ "${#M[@]}" -ge 2 ] || fail "${p}: expected two mem lines"
  [ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "${p}: frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
done
pass "32.4"
