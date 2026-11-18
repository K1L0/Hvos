#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
if ! cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -30; then fail "kernel build"; fi
if ! cargo xtask iso 2>&1 | tail -3; then fail "iso build"; fi

cargo xtask test-qemu --image target/hvos.iso --name bios19 --timeout 40 \
  --expect "[hvos] Phase 1 complete" --not "KERNEL PANIC" || fail "BIOS boot"

CODE=""; for f in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd /usr/share/ovmf/OVMF.fd; do
  [ -f "$f" ] && CODE="$f" && break; done
[ -n "$CODE" ] || fail "OVMF firmware not found (sudo apt install ovmf)"
ARGS=(--qemu-arg -drive --qemu-arg "if=pflash,format=raw,readonly=on,file=$CODE")
VARS=""; for f in /usr/share/OVMF/OVMF_VARS_4M.fd /usr/share/OVMF/OVMF_VARS.fd; do
  [ -f "$f" ] && VARS="$f" && break; done
if [ -n "$VARS" ]; then
  cp "$VARS" target/ovmf_vars.fd
  ARGS+=(--qemu-arg -drive --qemu-arg "if=pflash,format=raw,file=target/ovmf_vars.fd")
fi
cargo xtask test-qemu --image target/hvos.iso --name uefi19 --timeout 90 "${ARGS[@]}" \
  --expect "[hvos] Phase 1 complete" --not "KERNEL PANIC" || fail "UEFI boot"
pass "1.9"
