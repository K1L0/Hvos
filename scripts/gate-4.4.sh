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
IN='\r\r\rmem\rvm-create hello\rvm-run\rvm-kill 1\rvm-create hello\rvm-run\rvm-kill 2\rvm-create npf\rvm-run\rvm-kill 3\rvm-create hello\rvm-kill 4\rvm-kill 99\rvm-list\rmem\rquit\r'
cargo xtask test-qemu --image target/hvos.iso --name s44 --kvm --timeout 150 --input "$IN" \
  --expect "bye" --not "KERNEL PANIC" --not "UNHANDLED" --not "[exc] #" || fail "kill/leak session"
expect_after_prompt target/qemu-test/s44.log \
  "created domain 1" "killed domain 1" "created domain 2" "killed domain 2" \
  "created domain 3" "[npf] gpa=0x10000000" "[sched] d3 died" "killed domain 3" \
  "created domain 4" "killed domain 4" "error: no such domain" "no domains" "bye"
mapfile -t M < <(sed -n '/hvos> /,$p' target/qemu-test/s44.log | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
[ "${#M[@]}" -ge 2 ] || fail "expected two mem lines in the shell session"
[ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
pass "4.4"
