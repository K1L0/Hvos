# Virtual Interrupt Injection (`V_IRQ` / `EVENTINJ`), Event Channels & `CPUID`

## 1. Event Channel & vIRQ Hypercalls (`crates/hv-abi`)
- `Hc::EventBind = 27`: `(rdi = req_gpa, rsi = 0) -> port_id (u64)`
  - Reads `EventBindReq` (`#[repr(C)]`: `peer_domid: u32`, `vector: u8`, `_pad: [u8; 3]`) from caller RAM.
  - Validates `vector >= 32` (`0x20..=0xFF` external interrupt range; vectors `0..=31` are reserved CPU exceptions and return `Errno::Inval`).
  - Binds a bidirectional or directional notification port from `peer_domid` to `(caller_domid, vector)`.
- `Hc::EventSend = 28`: `(rdi = peer_domid, rsi = 0) -> 0`
  - Looks up the event binding from `caller_domid` to `peer_domid`, marks `vector` pending on `peer_domid`, and wakes `peer_domid` if halted.
- `Hc::VirqInject = 29`: `(rdi = target_domid, rsi = vector) -> 0`
  - Privileged (`dom0`-only) direct virtual interrupt injection (`32..=255`) into `target_domid`.

## 2. AMD SVM Virtual Interrupt Delivery (`V_IRQ` & `EVENTINJ`)
- Each `Domain` maintains a pending external interrupt slot (`pending_virq: Option<u8>`).
- Before `VMRUN` (in `vcpu::prepare_virq` / `sched`):
  - If `pending_virq == Some(vec)` and no exception is already queued in `EVENTINJ`:
    - If guest `RFLAGS.IF` (`1 << 9`) is **1** and guest interrupt shadow (`INTERRUPT_SHADOW & 1`) is **0**:
      - Consume `pending_virq` and write `event_inj(vec, EVT_INTR, None)` into VMCB `EVENTINJ` (`0x0A8`).
    - If guest `RFLAGS.IF` is **0** (interrupts masked in guest):
      - Arm VMCB `V_IRQ` (`bit 8` at VMCB control offset `0x060`), set `V_INTR_PRIO = 0xF` (`bits 19:16`), `V_INTR_VECTOR = vec` (`0x064`), and enable `INTERCEPT_VINTR` (`bit 20` of intercept vector 1 at `0x00C`).
      - When the guest executes `sti`, the CPU immediately exits with `VMEXIT_VINTR` (`0x64`), clears `V_IRQ` / `INTERCEPT_VINTR`, and injects `vec` via `EVENTINJ`.
- **`VMEXIT_HLT` (`0x78`) Handling:**
  - Advance guest `RIP` past `hlt` (`nRIP`), and if no `pending_virq` is queued, return `Outcome::Yield` so `dom0` regains control immediately instead of spinning until LAPIC timer preemption.

## 3. `CPUID` (`VMEXIT_CPUID = 0x72`) & MSR Filtering
- VMCB intercept vector 1 sets `INTERCEPT_CPUID` (`bit 18` at `0x00C`).
- `VMEXIT_CPUID` (`0x72`) dispatches to `crates/kernel/src/cpuid.rs`:
  - `EAX = 0x0000_0000`: returns `EAX = 0x0000_000D` and vendor `"GenuineIntel"` / `"AuthenticAMD"` (or host CPUID leaf 0).
  - `EAX = 0x0000_0001`: sets hypervisor-present bit `ECX[31] = 1` and clears `VMX` (`ECX[5] = 0`).
  - `EAX = 0x4000_0000`: returns `EAX = 0x4000_0001` and hypervisor signature `"HvosHvosHvos"` (`EBX = 0x736f7648`, `ECX = 0x736f7648`, `EDX = 0x736f7648`).
  - `EAX = 0x4000_0001`: returns hypervisor interface `"HV#1"` (`EAX = 0x3123_5648`).
  - `EAX = 0x8000_0001`: clears `SVM` bit (`ECX[2] = 0`) so guests never attempt nested virtualization.

## 4. `dom0>` Commands & Gate Expectations (`8.4`)
- `cpuid`: queries leaf `0x4000_0000` and prints `cpuid: leaf=0x40000000 sig=HvosHvosHvos max=0x40000001`.
- `vm-create irq-echo [name]`: creates a `domU` with an IDT entry for vector `0x40`, binds an event channel with `dom0` (`vector = 0x40`), offers a 4 KiB `hvchan` grant page at `0x0008_0000`, and executes `sti; hlt` in a loop.
- `irq-ping <id> <text>`: maps `<id>`'s grant page, writes `<text>` into `hvchan`, fires `Hc::EventSend(id)` to inject vector `0x40`, runs `<id>` for one slice, reads the reply, unmaps the grant page, and prints `irq-ping reply: irq-echo: <text>`.
