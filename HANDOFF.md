# HVOS Handoff: read this first

You are taking over an in-progress project from a previous agent (Hermes + a local Qwen model that kept
falling into repetition loops). Work is verified by scripts, not by anyone's say-so. Trust the repo and the
gates, not any agent's summary.

## 1. The project in one paragraph

HVOS is a from-scratch Type-1 hypervisor written in Rust (`no_std`, x86_64), booted by Limine. The long-term
goal has four phases: (1) bare-metal boot, (2) hypervisor core, (3) dom0 control domain with VirtIO and a CLI
shell, (4) per-app microVMs and a GUI VM whose compositor draws guest windows without a monolithic desktop.
**The host CPU is AMD (Ryzen 9 7900X), so the hypervisor uses AMD SVM (VMCB, VMRUN, nested page tables), not
Intel VMX.** Several early design notes in the chat history assumed Intel; section 8 translates them.

## 2. Environment

| Item | Value |
|---|---|
| OS | Windows 11 host, **WSL2 Ubuntu 24.04**, repo at `~/hvos` on the Linux filesystem (never under `/mnt/c`) |
| Toolchain | Rust nightly via `rust-toolchain.toml`, target `x86_64-unknown-none`, edition 2024 |
| Emulator | `qemu-system-x86_64`, plus `xorriso`, `ovmf`, `git`, `make`, `gcc` |
| KVM | `/dev/kvm` works (user is in group `kvm`); `kvm_amd nested=1`. **Nested SVM is verified working** |
| Earlier agent | Hermes Agent with Qwen3.8-27B served by LM Studio (OpenAI-compatible, port 9126) |

Facts measured on this machine (from the boot log):

| Mode | `[svm] probe` result |
|---|---|
| Plain QEMU (TCG, software SVM) | `nrips=false npt=false asids=16` |
| `--kvm` (real nested SVM) | `nrips=true npt=true asids=16 flush_by_asid=false vmcb_clean=true decode_assists=false` |

`decode_assists=false` means MMIO faults give no decoded instruction; we must decode ourselves later.

## 3. How the repo works (the harness)

| Path | Purpose |
|---|---|
| `AGENTS.md` | Rules for every session. Read it. |
| `docs/PROGRESS.md` | Task table: id, title, `todo/doing/done/blocked`, note |
| `docs/DECISIONS.md` | Every deviation, pinned API fact, and workaround. Append, never delete |
| `docs/ABI.md` | Hypercall/struct/GPA/protocol source of truth (mostly empty so far) |
| `docs/SVM.md` | AMD SVM reference facts used by Batch 2 |
| `docs/cards/<id>.md` | One task card per task (files, steps, gate) |
| `scripts/gate-<id>.sh` | One gate per task; exit 0 = pass. **Gates are fixed; do not edit them** |
| `scripts/gate-all.sh [prefix]` | Runs all gates in version order, stops at first failure |
| `scripts/ci.sh [--no-gates]` | `cargo fmt --check`, host crate tests, then all gates |
| `scripts/lib.sh` | Gate helpers (`pass`, `fail`, `need_cmd`, `build_iso`) |
| `xtask/` | Host tool: `cargo xtask iso`, `cargo xtask test-qemu` |
| `crates/` | `kernel` (bin `hvos-kernel`), `arch-x86_64`, `mm`, `svm-defs` |

Key commands:

```bash
cargo build -p hvos-kernel --target x86_64-unknown-none --release      # kernel (never a default [build] target)
cargo xtask iso                                                        # builds target/hvos.iso
cargo xtask test-qemu --image target/hvos.iso --name X --timeout 60 \
    --expect "text" --not "KERNEL PANIC" [--kvm]                       # boots headless, asserts on serial log
bash scripts/gate-2.6.sh                                               # one gate
bash scripts/ci.sh                                                     # everything; first failure is the next task
```

`test-qemu` writes `target/qemu-test/<name>.log`. `--kvm` means `-accel kvm -cpu host -smp 1`.

## 4. State at handoff

Verify this yourself with the commands in section 5 before trusting it.

| Batch | Tasks | Status |
|---|---|---|
| 0 Harness | 0.1 to 0.5 | done (tag `batch0-done`) |
| 1 Phase 1 bare-metal boot | 1.1 to 1.9 | done (tag `batch1-done`): serial, Limine, GDT/IDT/IST, frame allocator, heap, CPU and ACPI report, BIOS and UEFI boot |
| 2 SVM hypervisor core | 2.0 to 2.6 | done: kvm flag, `svm-defs`, contiguous alloc, SVM enable, VMCB build, VMRUN stub, exit loop. Verified under TCG **and** KVM |
| 2.7 negative tests | code written | **in progress**, see below |
| 2.8 teardown + marker | todo | |
| 2.9 KVM parity gate | todo | |

**Task 2.7 status.** Features `selftest-svm-ud` and `selftest-svm-badvmcb` and the code in
`crates/kernel/src/hv.rs` and `guest.rs` were written and build. The `ud2` case passes. The bad-VMCB case under
KVM failed because nested KVM reports `VMEXIT_INVALID` as `0xffffffff` (low 32 bits only), not `u64::MAX`.
The planned fix is a helper `svm_defs::normalize_exit_code(raw)` (returns `EXIT_INVALID` when the low 32 bits
are all ones) applied at **every** read of `OFF_EXIT_CODE` outside tests. **Check whether it was applied**
(`grep -rn normalize_exit_code crates/`). If not, apply it, then run `bash scripts/gate-2.7.sh`; it must print
`PASS: 2.7`. Then mark 2.7 done in `PROGRESS.md`, add a line to `DECISIONS.md`, and commit.

## 5. Resume checklist (do this before writing any code)

```bash
cd ~/hvos
git status --short                      # unexpected changes mean an interrupted session; inspect with git diff
git log --oneline | head -15
git tag
cat docs/PROGRESS.md
tail -40 docs/DECISIONS.md
bash scripts/ci.sh 2>&1 | tail -15      # the FIRST FAILURE line names the next unfinished task
pgrep -a qemu                           # must print nothing; kill strays
git diff batch1-done HEAD --stat -- scripts/ crates/svm-defs/tests crates/mm/tests    # review any gate or fixed-test change
```

Interpretation:
- `ci.sh` stopping at `gate-2.7.sh` or later gates is expected; earlier gates must all pass.
- Gate-script history should show only "stage" commits plus two reviewed fixes (`gate-1.4` builds with
  `--features selftest-bp`; `gate-2.1`/`2.2` hashes re-pinned after rustfmt). Anything else is suspicious.
- If the tree is dirty, the previous session was interrupted: either finish the work (builds + gate) or
  `git checkout . && git clean -fd` to restart that card. Do not leave half-written code.

## 6. Rules (also in AGENTS.md)

1. One task = one commit, message `<id>: <title>`. Update `PROGRESS.md` and run `cargo fmt --all` first.
2. **Never edit `scripts/gate-*.sh`, `scripts/lib.sh`, `scripts/gate-all.sh`, `scripts/ci.sh`, or files marked
   fixed in a card.** Fixed files: `crates/mm/tests/frame_alloc.rs`, `crates/mm/tests/contig.rs`,
   `crates/svm-defs/tests/layout.rs`, `crates/kernel/linker.ld`, `crates/kernel/build.rs`. Their hashes are
   pinned in gates. If one looks wrong, stop and report with evidence; do not edit it.
3. A task is done only when its gate exits 0 **in your session**. 3 failed attempts: mark `blocked`, write the
   symptom and last 40 log lines in `PROGRESS.md`, stop.
4. Every `unsafe` block has a `// SAFETY:` comment. Edition 2024: `#[unsafe(no_mangle)]`,
   `#[unsafe(link_section=...)]`, explicit `unsafe { asm!(..) }` even inside `unsafe fn`.
5. Pure logic goes in host-testable crates (add to `scripts/host-crates.txt`).
6. Do not weaken a gate to get a pass. Do not delete a failing test.
7. Keep outputs short; trim logs with `tail`. Record API facts you discover in `DECISIONS.md`.

## 7. Known gotchas (learned the hard way)

- `cargo fmt --all` rewrites files; gates check hashes of the fixed test files, which are now rustfmt-clean.
  Run `cargo fmt --all` then `git status`; fixed files must not show as modified.
- `limine` crate is 0.6.5: `MemmapRequest` (not `MemoryMapRequest`), Limine bootloader branch `v11.x-binary`.
- `x86_64` crate 0.15.5: handlers take `InterruptStackFrame` by value; `serial_println!` does not support inline
  `{var}` captures (use positional arguments).
- `__cpuid` / `__cpuid_count` are safe intrinsics on this toolchain; do not wrap them in `unsafe`.
- The breakpoint self-test is opt-in (`--features selftest-bp`) because later gates forbid `[exc] #` in logs.
- Self-test feature builds leave a non-default kernel behind; gates that use them rebuild the default kernel
  in a `trap`. After any manual feature build, rebuild the default and re-run `cargo xtask iso`.
- Nested KVM differs from TCG: `VMEXIT_INVALID` is `0xffffffff` there; NRIPS exists only under KVM (the
  `insn_len_fallback` path runs under TCG). Always run SVM changes under both modes.
- The `svm/run.rs` VMRUN stub was written by the previous agent from the card's mnemonic version; it assembles
  and works on this toolchain under both TCG and KVM. Do not rewrite it casually; capture
  `-d int,cpu_reset -D target/qemu.log` output first if the host faults.
- VMCB field offsets and IOPM/MSRPM bit layouts came from memory of the AMD manual and are pinned by
  `crates/svm-defs/tests/layout.rs`. Basic VMRUN, CPUID, VMMCALL, HLT, exceptions and invalid-VMCB paths are
  verified on KVM. **IOIO, MSR, and nested-page-fault intercepts have not been exercised on hardware yet.**
- In an interactive shell, `git diff` may open a pager; `git config --global core.pager cat` fixes that.

## 8. Roadmap and the Intel-to-AMD translation

Remaining Batch 2: finish 2.7, then 2.8 (call `svm::disable()`, assert EFER.SVME clear, print
`[hvos] Phase 2 complete`) and 2.9 (whole Phase 2 flow passes under `--kvm`).

Later phases (task cards for these do **not** exist yet; write them in the same card format first):

| Batch | Goal |
|---|---|
| 3 | Nested page tables (NPT) builder with host unit tests; real guest address space (guest no longer shares host CR3); IOPM and MSRPM policy; ASID allocation, TLB control, VMCB clean bits; scheduler for multiple vCPUs; `Domain`/`Vcpu` structs; hypercall dispatch over VMMCALL |
| 4 | dom0: loader (ELF and PVH), BootInfo, `dom0-rt` no_std guest, console hypercalls, domain create/build/destroy, PCI config mediation, virtio-blk and virtio-net drivers in dom0-rt, CLI shell (`hvsh`: tokenizer, line editor, command table, backend trait) |
| 5 | Linux as a guest: APIC and IOAPIC emulation with interrupt injection, PIT/TSC handling, CPUID and MSR filters, XSAVE state, ACPI synthesis, PVH boot, `/dev/hv` driver |
| 6 | Phase 4 plumbing: NPF-driven MMIO with an own instruction decoder, ioreq to a dom0 device model, event channels, grant tables (revoke by remapping to a poison page), `hvchan` rings |
| 7 | microVM per app (erofs rootfs, `hv-init`, `hv-vmm` device model, orchestrator `hv-orchd`), GUI VM with a framebuffer-direct compositor, in-guest `gui-agent`, `hvgui` protocol (fuzzed), `app-launch` pipeline, virtio-gpu and virtio-input backends |

Intel-to-AMD substitutions the earlier (Intel-written) design notes need:

| Intel design | AMD/SVM replacement |
|---|---|
| VMXON, VMCS, vmread/vmwrite | EFER.SVME, VM_HSAVE_PA, VMCB with fixed layout (`svm-defs`) |
| vmlaunch/vmresume, exit stub at HOST_RIP | VMRUN; execution simply continues after the instruction |
| EPT, INVEPT | NPT (nCR3, NESTED_CTL), `TLB_CTL`, ASIDs, `INVLPGA` |
| EPT violation / misconfig | `#VMEXIT NPF` (info1 error code, info2 = GPA) |
| I/O bitmaps, MSR bitmaps | IOPM (12 KiB), MSRPM (8 KiB, 2 bits per MSR) |
| VMX-preemption timer for time slices | **No equivalent.** Use the LAPIC timer on the host with the INTR intercept and GIF handling, or a cooperative design first |
| VMCALL | VMMCALL (already used: `nr` in guest rax) |
| Unrestricted guest | Not needed; SVM supports real/protected mode guests directly |
| Exit instruction length | `NextRIP` when NRIPS is set, else our own decoder (`insn_len_fallback`, to be extended) |
| VT-d / DMAR tables | AMD-Vi IOMMU / IVRS table |
| Event injection (entry interruption info) | VMCB `EVENT_INJ` field (`svm_defs::event_inj`) |
| Interrupt window exits | VINTR / virtual interrupt controls and `INTR` intercept |

Design decisions already made for later phases (keep unless there is a reason):
- Microvm-per-app isolation, not Rust namespaces; the GUI path is shared-memory grants plus a small validated
  protocol, with Wayland kept inside the app VM (`gui-agent`) and never parsed by the compositor from untrusted VMs.
- dom0 starts as a no_std guest (`dom0-rt`) to prove each mechanism; Linux dom0 comes after interrupts and XSAVE.
- Domain memory is identity-mapped for dom0 (no IOMMU yet, so dom0 is in the TCB).
- Hypercall ABI: number in rax, args in rdi, rsi, rdx, r10, r8; return in rax, negative = -errno; structs by
  guest-physical address; privileged calls checked by capability flags and CPL.

## 9. Task card format (use it for every new task)

```
# Card <id>: <title>
Depends: <ids>. Files: <only files this task may touch>
Already provided/fixed: <files not to edit>
Gate: bash scripts/gate-<id>.sh   (do NOT edit it)
1. step ...   (small, ordered; build after each step)
```

Gate scripts follow one pattern: build kernel and ISO (`build_iso`), run `cargo xtask test-qemu` with
`--expect` strings in order and `--not` strings, print `pass "<id>"`. Host-testable logic gets `cargo test` gates,
and tests that define an API are committed first as fixed files whose sha256 is pinned in the gate.

## 10. Working practices that kept things on the rails

- One card per session when the model is small; fresh context each session. State lives in files and git.
- Write the risky, repetitive, or memory-dependent code yourself or have a human review it (assembly stubs,
  register layouts, protocol constants), then add a unit test or a gate that pins it.
- After each card: run `bash scripts/ci.sh`, confirm `git status` is clean, confirm no gate or fixed file changed,
  and confirm `pgrep -a qemu` prints nothing.
- For SVM changes, run the gate under TCG and once under `--kvm`.
- Keep final reports to a few lines. If you notice yourself repeating text, stop and summarize.

## 11. First message for the new agent

> Read HANDOFF.md, AGENTS.md, docs/PROGRESS.md and the tail of docs/DECISIONS.md. Run the resume checklist in
> HANDOFF.md section 5 and report: git status, the first failing gate from `ci.sh`, and whether
> `normalize_exit_code` is in place. Do not write code until you have reported. Then finish task 2.7 as described
> in section 4, run `bash scripts/ci.sh`, and stop.

## Update at handoff time
- `normalize_exit_code` is NOT applied yet (grep finds nothing). Applying it is the first task (section 4).
- gate-2.5 was obsolete after card 2.6 and was updated by a human; gates 1.4 and 2.5 are the only gates edited this way, both logged in DECISIONS.md.
- `ci.sh` is expected to stop at gate-2.7.sh until the fix is in.

## Update: Batch 3 staged
- Batch 2 is done (tag batch2-done). Batch 3 cards are docs/cards/3.0.md .. 3.6.md, queue in docs/AUTORUN.md
  (the Batch 2 queue is kept as docs/AUTORUN-batch2.md). Reference facts: docs/NPT.md.
- Fixed tests (never edit): crates/npt/tests/npt.rs, crates/gmem/tests/gmem.rs, crates/hv-abi/tests/hv_abi.rs;
  provided guest payloads: crates/kernel/src/payloads.rs. scripts/guard.sh protects them.
- Batch 3 gates 3.3 to 3.6 run under KVM (nested paging does not exist in plain QEMU).
- Known untested: the CPL != 0 hypercall path (#GP injection); IOPM/MSRPM only partly exercised (cards 3.4).

## Update: Batch 4 staged (control shell)
- Batch 3 is done (tag batch3-done). Batch 4 cards are docs/cards/4.0.md .. 4.5.md; reference: docs/SHELL.md; rules: docs/AUTORUN.md
  (the Batch 3 queue is docs/AUTORUN-batch3.md).
- New fixed test: crates/hvsh/tests/hvsh.rs (protected by scripts/guard.sh). scripts/lib.sh gained expect_after_prompt (human edit).
- Scripted serial input in tests: `cargo xtask test-qemu --input '<text>'` (QEMU chardev file input-path; every script starts with \r\r\r).
- The shell lives inside the hypervisor behind `--features shell`; try it with `cargo xtask shell` after card 4.2.

## Update: Batch 5 staged (ELF64 loader, domain hypercalls, and `dom0-rt`)
- Batch 4 is done (tag batch4-done). Batch 5 cards are docs/cards/5.0.md .. 5.5.md; reference: docs/DOM0.md; rules: docs/AUTORUN.md
  (the Batch 4 queue is docs/AUTORUN-batch4.md).
- New fixed test: crates/elf64/tests/elf64.rs (protected by scripts/guard.sh).
- Privilege separation: `dom0-rt` builds as `boot/dom0.elf` inside `target/hvos.iso` and boots under `--features dom0` as Domain 1 (`privileged = true`), spawning and destroying an unprivileged `domU` via `hv-abi` hypercalls.

## Update: Batch 6 staged (LAPIC timer preemption + `dom0>` interactive shell)
- Batch 5 is done (tag batch5-done). Batch 6 cards are docs/cards/6.0.md .. 6.5.md; reference: docs/DOM0.md; rules: docs/AUTORUN.md
  (the Batch 5 queue is docs/AUTORUN-batch5.md).
- Preemption: host LAPIC timer (vector 0x20) + VMCB `W3_INTR` exit (`0x60`) yields CPU-bound guests cleanly.
- Control plane: `hvsh` runs inside `dom0-rt` over `hv-abi` hypercalls (`cargo xtask dom0-shell`).

## Update: Batch 7 staged (Cross-Domain Grant Tables & `hvchan` SPSC Ring Channels)
- Batch 6 is done (tag batch6-done). Batch 7 cards are docs/cards/7.0.md .. 7.5.md; reference: docs/CHAN.md; rules: docs/AUTORUN.md
  (the Batch 6 queue is docs/AUTORUN-batch6.md).
- Grants: `GrantOffer`, `GrantMap`, `GrantUnmap`, `GrantRevoke` map `domU` frames into `dom0` NPT safely and tear down on `DomDestroy`.
- Channels: `crates/hvchan` (`#![no_std]`) provides a TOCTOU-safe SPSC ring buffer over grant-mapped pages (`chan-ping` in `dom0>`).

## Update: Batch 8 staged (Virtual Interrupt Injection, Event Channels & CPUID/MSR Virtualization)
- Batch 7 is done (tag batch7-done). Batch 8 cards are docs/cards/8.0.md .. 8.5.md; reference: docs/VIRQ.md; rules: docs/AUTORUN.md
  (the Batch 7 queue is docs/AUTORUN-batch7.md).
- Virtual Interrupts: `EventBind`, `EventSend`, `VirqInject` deliver vector `>= 32` via `EVENTINJ` / `V_IRQ` and wake `VMEXIT_HLT` guests cleanly.
- CPUID & MSRs: `VMEXIT_CPUID` exposes leaves `0x4000_0000..=0x4000_0001` (`HvosHvosHvos` / `HV#1`) and masks nested `SVM` capability bits.

## Update: Batch 9 staged (Virtual PCI Bus 0xCF8/0xCFC & Paravirtualized VirtIO Devices)
- Batch 8 is done (tag batch8-done). Batch 9 cards are docs/cards/9.0.md .. 9.5.md; reference: docs/VIRTIO.md; rules: docs/AUTORUN.md
  (the Batch 8 queue is docs/AUTORUN-batch8.md).
- Virtual PCI Bus: `0x0CF8`/`0x0CFC` Configuration Mechanism #1 exposing `00:01.0` `virtio-console` (`BAR0 0xC000`, `IRQ 0x41`) and `00:02.0` `virtio-blk` (`BAR0 0xC040`, `IRQ 0x42`).
- VirtIO Backend: bounds-checked split virtqueue (`vring`) walker + 64 KiB `virtio-blk` ramdisk and `virtio-console` TX/RX.

## Update: Batch 10 staged (Linux x86-64 bzImage Guest Boot & 16550A UART Emulation)
- Batch 9 is done (tag batch9-done). Batch 10 cards are docs/cards/10.0.md .. 10.5.md; reference: docs/LINUX_GUEST.md; rules: docs/AUTORUN.md
  (the Batch 9 queue is docs/AUTORUN-batch9.md).
- Linux Boot Loader: `crates/linux-boot` parses `bzImage` (`HdrS`) and populates `BootParams` + E820; `Hc::DomLoadLinux = 30` initializes 64-bit identity page tables and `startup_64` entry (`RIP = 0x10_0200`, `RSI = 0x7000`).
- Serial & ISA Emulation: per-domain 16550A COM1 UART (`0x3F8..=0x3FF`) flushes `[linux-ttyS0]` lines cleanly alongside legacy PIC/PIT port stubs.

## Update: Batch 11 staged (Guest MSRs, Virtual Local APIC & Timer vIRQ, Bidirectional COM1 RX)
- Batch 10 is done (tag batch10-done). Batch 11 cards are docs/cards/11.0.md .. 11.5.md; reference: docs/VLAPIC_MSR.md and docs/LINUX_GUEST.md; rules: docs/AUTORUN.md
  (the Batch 10 queue is docs/AUTORUN-batch10.md).
- Virtual Local APIC: `crates/vlapic` emulates xAPIC MMIO (`0xFEE0_0000`) and periodic/one-shot timer interrupts injected via VMCB `EVENTINJ`/`V_IRQ`.
- Guest MSRs & COM1 RX: `GuestMsrs` handles Linux early-boot MSRs (`PAT`, `MTRR`, `APIC_BASE`, `SYSCALL`, `FS`/`GS`), and `Hc::DomConsoleInput = 31` feeds bytes into the guest 16550A RX FIFO.
