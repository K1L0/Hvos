#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
restore() {
  cargo build -p hvos-kernel --target x86_64-unknown-none --release >/dev/null 2>&1 || true
  cargo xtask iso >/dev/null 2>&1 || true
}
trap restore EXIT
build_iso --features shell
IN='\r\r\rvm-create hello\rvm-create hello web\rvm-create bogus\rvm-list\rvm-run\rvm-list\rquit\r'
cargo xtask test-qemu --image target/hvos.iso --name s43 --kvm --timeout 120 --input "$IN" \
  --expect "bye" --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "vm commands under KVM"
expect_after_prompt target/qemu-test/s43.log \
  "created domain 1 (d1) payload=hello" "created domain 2 (web) payload=hello" \
  "error: unknown payload" "ID NAME STATE PAYLOAD" "1 d1 ready hello" "2 web ready hello" \
  "(d1) hello tick 0" "(d2) hello tick 0" "(d1) hello tick 1" "(d2) hello tick 1" \
  "(d1) hello tick 2" "(d2) hello tick 2" "[hvos] scheduler: all domains finished" \
  "1 d1 halted hello" "2 web halted hello" "bye"
# plain QEMU: vm commands must refuse cleanly
cargo xtask test-qemu --image target/hvos.iso --name s43tcg --timeout 90 \
  --input '\r\r\rvm-create hello\rquit\r' --expect "bye" \
  --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "plain QEMU run"
expect_after_prompt target/qemu-test/s43tcg.log "error: nested paging unavailable (use KVM)" "bye"
pass "4.3"
