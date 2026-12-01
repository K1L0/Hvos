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
IN='\r\r\rhelp\rsys-info\rmem\recho "all good" x\rvm-create hello\rvm-create hello\rvm-list\rvm-run\rvm-list\rvm-kill 1\rvm-kill 2\rvm-list\rmem\rbogus\rquit\r'
cargo xtask test-qemu --image target/hvos.iso --name s45 --kvm --timeout 150 --input "$IN" \
  --expect "bye" --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "demo session"
expect_after_prompt target/qemu-test/s45.log \
  "commands:" "vm-create" "vm-run" "vm-kill" "cpu     : " "svm     : nrips=" "mem: free=" "all good x" \
  "created domain 1" "created domain 2" "1 d1 ready hello" "2 d2 ready hello" \
  "(d1) hello tick 0" "(d2) hello tick 0" "(d2) hello tick 2" "[hvos] scheduler: all domains finished" \
  "1 d1 halted hello" "2 d2 halted hello" "killed domain 1" "killed domain 2" "no domains" "mem: free=" \
  "unknown command 'bogus' (try 'help')" "bye"
mapfile -t M < <(sed -n '/hvos> /,$p' target/qemu-test/s45.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked in the demo session"
grep -q "cargo xtask shell" docs/SHELL.md || fail "docs/SHELL.md must document 'cargo xtask shell'"
bash scripts/gate-all.sh 3. || fail "Batch 3 regression"
pass "4.5"
