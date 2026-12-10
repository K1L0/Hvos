#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
need_cmd qemu-system-x86_64
{ [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || fail "no read/write access to /dev/kvm"
cargo test -p hv-abi -p linux-boot -p vlapic -p virtio-modern -p xtask --quiet || fail "host unit tests failed"
build_iso --dom0-shell
mkdir -p target/qemu-test
truncate -s 280M target/qemu-test/nvme-30.3.img
truncate -s 280M target/qemu-test/nvme-31.3.img

run_one() {
  local p="$1"
  local common=(--image target/hvos.iso --name "$p" --kvm --timeout 340 --not "KERNEL PANIC" --not UNHANDLED --not "[exc] #")
  case "$p" in
    p300)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 2 \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-gui-profile-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_GUI_PTR_OK --expect HVOS_GUI_PROFILE_OK --expect bye \
        --not HVOS_GUI_PROFILE_FAIL
      ;;
    p301)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-alpine-xorg-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_XORG_OPENBOX_OK --expect HVOS_XORG_TAB_OK --expect bye \
        --not HVOS_XORG_OPENBOX_FAIL
      ;;
    p302)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -m --qemu-arg 1536M \
        --input '\r\r\rmem\nvm-doom-test\nmem\nquit\n' \
        --expect 'dom0> ' --expect HVOS_FBDOOM_OK --expect HVOS_FBDOOM_INPUT_OK \
        --expect HVOS_DOOM_TAB_OK --expect bye --not HVOS_FBDOOM_FAIL
      ;;
    p303)
      ./target/debug/xtask test-qemu "${common[@]}" \
        --qemu-arg -smp --qemu-arg 4 \
        --qemu-arg -m --qemu-arg 1536M \
        --qemu-arg -drive --qemu-arg "file=target/qemu-test/nvme-30.3.img,format=raw,if=none,id=nvme0" \
        --qemu-arg -device --qemu-arg "nvme,serial=hvos0,drive=nvme0" \
        --input '\r\r\rmem\nvm-alpine-desktop --gui-test\nmem\nquit\n' \
        --expect '[nvme]' --expect 'dom0> ' --expect HVOS_ALPINE_GUI_WORKSTATION_OK --expect bye \
        --not HVOS_GUI_WS_FAIL --not HVOS_FBDOOM_FAIL
      ;;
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
  esac
}
export -f run_one

# Run lighter gates in parallel (-P 3) and heavy 3-VM workstation gates with dedicated CPU headroom.
printf '%s\n' p300 p301 p302 p310 p311 p312 \
  | xargs -d '\n' -P 3 -I {} bash -c 'run_one "$1"' _ {} \
  || fail "Batch 30-31 parallel regression failed"
printf '%s\n' p303 p313 \
  | xargs -d '\n' -P 1 -I {} bash -c 'run_one "$1"' _ {} \
  || fail "Batch 30-31 workstation regression failed"

for tok in HVOS_GUI_MEM_OK HVOS_VAULT_MEM_OK; do
  grep -q "$tok" target/qemu-test/p300.log || fail "missing marker $tok in p300.log"
done
for tok in HVOS_GUI_WS_OPENBOX_OK HVOS_GUI_WS_CLIP_OK HVOS_GUI_WS_VAULT_AIRGAP_OK HVOS_FBDOOM_OK HVOS_FBDOOM_INPUT_OK; do
  grep -q "$tok" target/qemu-test/p303.log || fail "missing marker $tok in p303.log"
done
for tok in HVOS_XORG_OPENBOX_OK HVOS_GUI_SMP_NPROC_OK HVOS_GUI_WS_VAULT_AIRGAP_OK HVOS_FBDOOM_OK HVOS_FBDOOM_INPUT_OK; do
  grep -q "$tok" target/qemu-test/p313.log || fail "missing marker $tok in p313.log"
done

for p in p300 p301 p302 p303 p310 p311 p312 p313; do
  mapfile -t M < <(sed -n '/dom0> /,$p' "target/qemu-test/${p}.log" | grep -o 'mem: free=[0-9]*' | sed 's/.*=//')
  [ "${#M[@]}" -ge 2 ] || fail "${p}: expected two mem lines"
  [ "${M[0]}" = "${M[${#M[@]}-1]}" ] || fail "${p}: frames leaked: free=${M[0]} before, free=${M[${#M[@]}-1]} after"
done
pass "31.4"
