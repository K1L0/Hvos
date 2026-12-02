# Batch 11: Guest Early-Boot MSRs, Virtual Local APIC & Bidirectional COM1 RX

## 1. Virtual Local APIC (`crates/vlapic`, MMIO `0xFEE0_0000..=0xFEE0_0FFF`)
- xAPIC register offsets (32-bit aligned reads/writes):
  - `0x020` (`ID`): default `0` (BSP APIC ID 0)
  - `0x030` (`VERSION`): `0x0005_0014` (integrated APIC, 6 LVT entries)
  - `0x080` (`TPR`): Task Priority Register
  - `0x0B0` (`EOI`): write clears the highest-priority bit in `ISR`
  - `0x0F0` (`SVR`): Spurious Interrupt Vector Register (bit 8 = APIC software enable; default `0x0000_00FF`)
  - `0x320` (`LVT_TIMER`): bits `7:0` vector, bit `16` mask (default masked `0x0001_0000`), bits `18:17` mode (`00` one-shot, `01` periodic)
  - `0x380` (`TIMER_ICR`): Initial Count Register (writing starts/reloads `CCR`)
  - `0x390` (`TIMER_CCR`): Current Count Register
  - `0x3E0` (`TIMER_DCR`): Divide Configuration Register
- Also readable: `ISR` `0x100..=0x170` and `IRR` `0x200..=0x270` (16-byte stride; IRR is never set). `ID` keeps bits 31:24 only; `TPR` keeps bits 7:0.
- `Vlapic::tick(&mut self, delta: u32) -> Option<u8>` (`sched.rs` calls `tick(1)` on every host timer `EXIT_INTR` and on guest `HLT`; `DCR` is stored but not applied):
  - If APIC is software-enabled (`SVR & 0x100 != 0`) and `CCR > 0`: subtracts `delta` (saturating to `0`).
  - When `CCR` reaches `0`: reloads `CCR = ICR` if periodic mode (`(LVT_TIMER >> 17) & 3 == 1`), and if unmasked (`LVT_TIMER & 0x10000 == 0`), sets that vector's `ISR` bit and returns `Some((LVT_TIMER & 0xFF) as u8)`, which `sched.rs` stores in `pending_virq`.
- `#NPF` MMIO decoding (`0xFEE0_0000..0xFEE0_1000`):
  - Decodes guest 32-bit `mov r32, [mem]` (`0x8B`), `mov [mem], r32` (`0x89`), and `mov dword ptr [mem], imm32` (`0xC7 /0`) with optional REX prefix (`0x40..=0x4F`), dispatches to `dom.vlapic.mmio_read`/`mmio_write`, and advances `RIP` by the decoded instruction length. Any other instruction (or a RIP outside RAM) is not handled and falls through to the fatal `[npf]` path.

## 2. Extended Guest MSRs (`crates/kernel/src/msr.rs`)
- Per-domain `GuestMsrs` attached to `Domain`:
  - `0x0000_001B` (`IA32_APIC_BASE`): default `0xFEE0_0900` (BSP | xAPIC Enable)
  - `0x0000_00FE` (`IA32_MTRRCAP`): read-only `0`
  - `0x0000_01A0` (`IA32_MISC_ENABLE`): default `0x1` (Fast Strings)
  - `0x0000_0277` (`IA32_PAT`): default `0x0007_0406_0007_0406`
  - `0x0000_02FF` (`IA32_MTRR_DEF_TYPE`): default `0x0000_0C06`
  - `0xC000_0081..=0xC000_0084` (`STAR`, `LSTAR`, `CSTAR`, `SFMASK`)
  - `0xC000_0100..=0xC000_0102` (`FS_BASE`, `GS_BASE`, `KERNEL_GS_BASE`)
  - `0xC000_0103` (`IA32_TSC_AUX`)
- Unlisted MSRs read `0` and ignore writes (no `#GP`). `rdmsr` of `0x10` (TSC) and EFER return live values; `wrmsr` to either injects `#GP(0)` without advancing `RIP`.
- `VMEXIT_MSR` routes reads/writes through `dom.msrs`, syncing `STAR`/`LSTAR`/`CSTAR`/`SFMASK`/`FS_BASE`/`GS_BASE`/`KERNEL_GS_BASE` with the VMCB save area and advancing `RIP`.

## 3. Bidirectional COM1 RX (`Hc::DomConsoleInput = 32`)
- `Hc::DomConsoleInput = 32`: `(rdi = dom_id, rsi = byte) -> 0` (privileged `dom0`-only).
- Pushes `(byte & 0xFF) as u8` into `dom.uart`'s 32-byte RX FIFO (`LSR.DR = 0x01`); a full FIFO returns `Inval`, an unknown `dom_id` returns `NoEnt`. `RBR` pops the oldest byte; `IIR` always reads `0x01`.
- If `dom.uart.ier & 0x01 != 0`, raises COM1 RX `vIRQ` (`0x24`) on the target domain and wakes it if halted.

## 4. Interactive Linux Guest & `vm-linux-sh` (`11.4`)
- `vm-linux-sh` in `dom0>` boots the Linux guest with `cmdline` `"console=ttyS0 earlyprintk=serial,0x3f8,115200 hvos.shell=1"`, feeds `uname\n`, `ticks\n`, and `poweroff\n` via `Hc::DomConsoleInput`, verifies `[linux-ttyS0]` responses (`vlapic: 3 ticks ok`, `Linux hvos 6.12.0-hvos x86_64`, `System halted.`), destroys the domain, and leaves `mem` free frames unchanged.
