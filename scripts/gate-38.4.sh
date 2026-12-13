#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p xtask --quiet || fail "host unit tests failed"
cargo xtask build-alpine-gui --force || fail "build-alpine-gui failed"

# Card 38.4: every Xorg module the config can reach must be present in the read-only gui-rootfs.
for so in \
  /usr/lib/xorg/modules/drivers/modesetting_drv.so \
  /usr/lib/xorg/modules/drivers/fbdev_drv.so \
  /usr/lib/xorg/modules/input/evdev_drv.so \
  /usr/lib/xorg/modules/input/libinput_drv.so \
  /usr/lib/xorg/modules/extensions/libglx.so; do
  debugfs -R "stat $so" target/alpine-gui/gui-rootfs.ext4 2>&1 | grep -q "Inode:" \
    || fail "gui-rootfs.ext4 missing $so (run: cargo xtask build-alpine-gui --force)"
done

build_iso --dom0-shell

mkdir -p target/qemu-test
truncate -s 280M target/qemu-test/nvme-38.4.img

# Real Xorg :0 + Openbox + xterm + PCManFM on the Alpine-rootfs [GUI] tab (which has a populated
# /usr/lib, exercising the `/usr/lib/xorg` bind-mount) with BOTH the host persistence disk and the
# read-only gui-rootfs (`persist0` + `gui0`) AND an NVMe drive attached — the guest `/init` scans
# `/dev/vd*` for the gui-rootfs volume rather than assuming `/dev/vdb`, so the extra host disks
# never break `/mnt/gui`.
cargo xtask test-qemu --image target/hvos.iso --name p384-xorg --kvm --timeout 240 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-38.4.img,format=raw,if=none,id=nvme0" \
  --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
  --input '\r\r\rmem\nvm-real-xorg-test\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' --expect 'dom0> ' \
  --expect HVOS_REAL_XORG_SESSION_OK --expect HVOS_REAL_XORG_TAB_OK --expect bye \
  --not HVOS_REAL_XORG_FAIL --not HVOS_XORG_OPENBOX_FAIL \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "Real Xorg (Alpine /usr/lib, persist0+gui0+nvme0) session test failed"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' target/qemu-test/p384-xorg.log | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder.
FAULT_COUNT=$(grep -a -c 'TRACE_FAULT' target/qemu-test/p384-xorg.log || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT entries"

pass "38.4"
