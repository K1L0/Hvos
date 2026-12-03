#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_file crates/ioapic/tests/pci_irq.rs
H="$(sha256sum crates/ioapic/tests/pci_irq.rs | cut -d' ' -f1)"
[ "$H" = "d8c227be3bd4b1d93f5cb8d07958333557ba2834d3a084aec70e1cb2f19305dc" ] || fail "crates/ioapic/tests/pci_irq.rs was modified (it is fixed)"
cargo test -p ioapic 2>&1 | tail -30
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "ioapic tests failed"
cargo build -p ioapic --target x86_64-unknown-none --release 2>&1 | tail -10
[ "${PIPESTATUS[0]}" -eq 0 ] || fail "ioapic must build no_std"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
build_iso --dom0-shell
cargo xtask test-qemu --image target/hvos.iso --name p131 --kvm --timeout 180 \
  --input '\r\r\rmem\nvm-linux-real\nmem\nquit\n' \
  --expect 'dom0> ' --expect HVOS_REAL_LINUX_READY --expect HVOS_REAL_OK --expect bye \
  --not 'KERNEL PANIC' --not UNHANDLED --not '[exc] #' || fail "linux regression after irq routing change"
pass "13.1"
