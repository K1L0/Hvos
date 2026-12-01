#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
OUT="$(cargo xtask shell --dry-run 2>&1)" || fail "cargo xtask shell --dry-run failed"
echo "$OUT" | grep -q -- '--features shell' || fail "dry run must show the --features shell build"
echo "$OUT" | grep -q -- '-serial mon:stdio' || fail "dry run must show -serial mon:stdio"
echo "$OUT" | grep -q -- 'target/hvos.iso' || fail "dry run must show the ISO"
build_iso --features shell
IN='\r\r\rhelp\rsys-info\rmem\rquit\r'
cargo xtask test-qemu --image target/hvos.iso --name s42tcg --timeout 90 --input "$IN" \
  --expect "hvos> " --expect "bye" --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "shell under plain QEMU"
expect_after_prompt target/qemu-test/s42tcg.log "commands:" "sys-info" "hvos    : 0.1" "cpu     : " \
  "svm     : nrips=" "frames  : " "mem: free=" "bye"
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo xtask test-qemu --image target/hvos.iso --name s42 --kvm --timeout 120 --input "$IN" \
  --expect "[hvos] Phase 3 complete" --expect "hvos> " --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "shell under KVM"
expect_after_prompt target/qemu-test/s42.log "npt=true" "mem: free=" "bye"
pass "4.2"
