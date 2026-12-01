#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
cargo build -p dom0-rt --target x86_64-unknown-none --release 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "dom0-rt build failed"
cargo xtask iso 2>&1 | tail -15
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "xtask iso failed"
need_file target/iso_root/boot/dom0.elf
grep -q "dom0.elf" target/iso_root/boot/limine/limine.conf || grep -q "dom0.elf" target/iso_root/limine.conf || fail "limine.conf must reference dom0.elf"
pass "5.3"
