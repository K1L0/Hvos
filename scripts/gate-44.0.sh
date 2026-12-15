#!/usr/bin/env bash
# Card 44.0: Debian 13 (`trixie`) `glibc` template (`debian-13`) gate.
# A single KVM q35 session runs with `HVOS_GUI_TEMPLATE=debian` so the read-only `gui0` slot
# carries `target/debian-trixie/trixie-rootfs.ext4`. `dom0> vm-template list` reports
# `debian-13(id=4,glibc)`, `vm-template info debian-13` reports `family=debian libc=glibc`, and
# `vm-debian-template-test` clones a `[WORK]` `debian-13` AppVM (CowPersist on persist0 slot 0),
# boots the Debian rootfs via overlayfs (writable CoW upper layer + persistent `/home` slice),
# asserts `current_clocksource == tsc`, runs the dynamically-linked `/usr/local/bin/hvos-glibc-probe`
# (`HVOS_DEBIAN_GLIBC_OK`), writes `/home/debian-keep.txt` + `/etc/debian-wipe.txt`, resets the root
# CoW delta (`vm-template reset-cow`, `cow_gen 0->1`, `/home` untouched), respawns and verifies
# `/home/debian-keep.txt` persisted while `/etc/debian-wipe.txt` is gone (`HVOS_DEBIAN_PHASE_CHECK_OK`),
# and tears down with `mem: free=` before == after and zero `TRACE_FAULT` (`kind=7`) entries
# -> PASS: 44.0.
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"

cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask --quiet || fail "host unit tests failed"

# Build (or reuse the cached) Debian 13 trixie glibc rootfs image and the Alpine base images.
cargo xtask build-debian-trixie || fail "build-debian-trixie failed"
cargo xtask build-alpine-gui || fail "build-alpine-gui failed"
cargo xtask build-alpine-xfce || fail "build-alpine-xfce failed"

# Verify the cached trixie rootfs carries the required packages + dynamic glibc probe.
for f in \
  /sbin/init \
  /usr/local/bin/hvos-glibc-probe \
  /bin/bash \
  /usr/bin/curl \
  /usr/bin/ip \
  /usr/bin/wg \
  /etc/hvos-debian-release \
  /etc/ssl/certs/ca-certificates.crt \
  /lib64/ld-linux-x86-64.so.2 \
  /usr/lib/x86_64-linux-gnu/libc.so.6; do
  debugfs -R "stat $f" target/debian-trixie/trixie-rootfs.ext4 2>&1 | grep -q "Inode:" \
    || fail "trixie-rootfs.ext4 missing $f (run: cargo xtask build-debian-trixie --force)"
done
# The glibc probe must be dynamically linked (interpreter /lib64/ld-linux-x86-64.so.2, NEEDED libc.so.6).
debugfs -R "dump /usr/local/bin/hvos-glibc-probe /tmp/gate-44.0-probe" \
  target/debian-trixie/trixie-rootfs.ext4 >/dev/null 2>&1
file /tmp/gate-44.0-probe | grep -q "dynamically linked" \
  || { rm -f /tmp/gate-44.0-probe; fail "hvOS-glibc-probe is not dynamically linked"; }
readelf -d /tmp/gate-44.0-probe 2>/dev/null | grep -q 'NEEDED.*libc.so.6' \
  || { rm -f /tmp/gate-44.0-probe; fail "hvOS-glibc-probe does not link libc.so.6"; }
rm -f /tmp/gate-44.0-probe

build_iso --dom0-shell

HVOS_GUI_TEMPLATE=debian cargo xtask test-qemu --image target/hvos.iso --name p440-debian --kvm --timeout 900 \
  --qemu-arg -M --qemu-arg q35 \
  --qemu-arg -smp --qemu-arg 4 \
  --qemu-arg -m --qemu-arg 1536M \
  --input '\r\r\rmem\nvm-template list\nvm-template info debian-13\nvm-debian-template-test\nmem\nquit\n' \
  --expect '[host-blk] gui-rootfs ro' \
  --expect 'dom0> ' \
  --expect 'debian-13(id=4,glibc)' \
  --expect 'vm-template: info name=debian-13 id=4 family=debian libc=glibc' \
  --expect 'HVOS_GUEST_CLOCKSOURCE_OK current=tsc' \
  --expect 'HVOS_DEBIAN_GLIBC_OK version=' \
  --expect 'HVOS_DEBIAN_OS_RELEASE_OK' \
  --expect 'HVOS_DEBIAN_PHASE_WRITE_OK' \
  --expect 'vm-debian-template-test: clone dom=d' \
  --expect 'HVOS_DEBIAN_PHASE_CHECK_OK' \
  --expect 'vm-debian-template-test: respawn dom=d' \
  --expect 'HVOS_DEBIAN_TEMPLATE_OK' \
  --expect bye \
  --not 'HVOS_DEBIAN_PHASE_CHECK_FAIL' --not 'HVOS_GUEST_CLOCKSOURCE_FAIL' \
  --not 'HVOS_COW_LOWERD_FAIL' --not 'HVOS_DEBIAN_GLIBC_FAIL' \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' \
  || fail "debian-13 glibc template AppVM test failed"

LOG="target/qemu-test/p440-debian.log"

# The template catalog must list debian-13 with the glibc tag and the info command must describe it.
grep -a -q 'vm-template: templates .*debian-13(id=4,glibc)' "$LOG" \
  || fail "vm-template list did not report debian-13 (glibc)"
grep -a -q 'vm-template: info name=debian-13 id=4 family=debian libc=glibc' "$LOG" \
  || fail "vm-template info debian-13 did not report the Debian glibc template"

# The Debian guest must select the TSC clocksource, run the dynamic glibc probe, and complete the
# /home persist + root CoW reset cycle (both phases seen).
grep -a -q 'HVOS_GUEST_CLOCKSOURCE_OK current=tsc' "$LOG" \
  || fail "guest did not select the tsc clocksource"
grep -a -q 'HVOS_DEBIAN_GLIBC_OK version=' "$LOG" \
  || fail "guest did not execute the dynamic glibc probe"
grep -a -q 'HVOS_DEBIAN_PHASE_WRITE_OK' "$LOG" \
  || fail "debian template phase write did not complete"
grep -a -q 'HVOS_DEBIAN_PHASE_CHECK_OK' "$LOG" \
  || fail "debian template phase check did not complete"
grep -a -q 'HVOS_DEBIAN_TEMPLATE_OK template=debian-13' "$LOG" \
  || fail "debian template test did not report HVOS_DEBIAN_TEMPLATE_OK"
grep -a -q 'vm-template: reset-cow dom=d[0-9][0-9]* cow_gen=1' "$LOG" \
  || fail "vm-template reset-cow did not bump cow_gen to 1"
grep -a -q 'vm-template: appvm .*zone=work .*template=debian-13 .*mode=cow-persist .*cow_gen=0' "$LOG" \
  || fail "vm-template list did not show the bound [WORK] debian-13 child at cow_gen=0"

# Verify zero leaked frames (mem: free= before == after).
mapfile -t M < <(sed -n '/dom0> /,$p' "$LOG" | grep -a -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected at least two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"

# Verify zero TRACE_FAULT entries in the flight recorder (`kind=7`).
FAULT_COUNT=$(grep -a -c 'kind=7' "$LOG" || true)
[ "$FAULT_COUNT" -eq 0 ] || fail "found $FAULT_COUNT TRACE_FAULT (kind=7) entries"

pass "44.0"
