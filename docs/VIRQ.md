# Virtual Interrupt Injection (`V_IRQ` / `EVENTINJ`), Event Channels & `CPUID`

## 1. Event Channel & vIRQ Hypercalls (`crates/hv-abi`, `crates/kernel/src/event.rs`)
- `Hc::EventBind = 27`: `(rdi = req_gpa, rsi = 0) -> port_id (u64)`
  - Reads `EventBindReq` (`#[repr(C)]`, 8 bytes: `peer_domid: u32`, `vector: u8`, `_pad: [u8; 3]`) from caller RAM.
  - The caller is the RECEIVER: the binding is the directed port `peer_domid (sender) -> caller (target)` delivering `vector`.
  - `vector < 32` (CPU exception range) or `peer_domid == caller` -> `Errno::Inval`. The peer id is not checked for existence at bind time.
  - Rebinding the same `(sender, target)` pair updates the vector and returns the existing port id. Ports are unidirectional; ids start at 1.
- `Hc::EventSend = 28`: `(rdi = peer_domid, rsi = 0) -> 0`
  - Looks up the binding `caller -> peer_domid` (no binding -> `NoEnt`), sets the peer's `pending_virq = Some(vector)` and clears its `halted` flag. One pending slot: a second send before delivery overwrites the first.
- `Hc::VirqInject = 29`: `(rdi = target_domid, rsi = vector) -> 0`
  - Privileged (`dom0`-only, else `Perm`). `vector > 0xFF` or `< 32` -> `Inval`; unknown target -> `NoEnt`.
- `dom_destroy` drops every binding that involves the victim (`event::cleanup_domain`).

## 2. AMD SVM Virtual Interrupt Delivery (`V_IRQ` & `EVENTINJ`)
- Each `Domain` has one pending external interrupt slot (`pending_virq: Option<u8>`).
- `sched::prepare_virq` runs before every `VMRUN`:
  - If an event is already valid in `EVENTINJ`, do nothing (retry on the next entry).
  - If guest `RFLAGS.IF` (`1 << 9`) is 1 and the guest interrupt shadow (`INT_STATE & 1`) is 0: clear `V_IRQ` and the VINTR intercept, write `event_inj(vec, EVT_EXT_INTR, None)` into `EVENTINJ` (`0x0A8`), clear `pending_virq` and `halted`.
  - Otherwise arm `V_IRQ` (`INT_CTL` at `0x060`, bit 8), `V_INTR_PRIO = 0xF` (bits 19:16), `V_INTR_VECTOR = vec` (`0x064`), and set the VINTR intercept (`W3_VINTR = 1 << 4` of the intercept word at `0x00C`).
- `VMEXIT_VINTR`: `sched::disarm_vintr` clears `V_IRQ` and the intercept, then the loop continues; the next `prepare_virq` injects through `EVENTINJ`.
- `VMEXIT_HLT` (`0x78`, `W3_HLT = 1 << 24`):
  - Guest `RFLAGS.IF == 0`: nothing can wake the guest, so `hlt` means finished (`Outcome::Halt`; legacy behaviour).
  - `IF == 1`: advance `RIP` via nRIP. If `pending_virq` is set, continue (injected on the next entry). Otherwise set `halted = true` and return `Outcome::Yield` so the caller regains control instead of waiting for LAPIC timer preemption. `EventSend`/`VirqInject` clear `halted`.

## 3. `CPUID` (`VMEXIT_CPUID = 0x72`) & MSR Filtering
- The intercept is `W3_CPUID` (`1 << 18`) in the word at `0x00C`. `VMEXIT_CPUID` dispatches to `cpuid::handle_cpuid` (`crates/kernel/src/cpuid.rs`), which writes EAX/EBX/ECX/EDX and advances `RIP` via nRIP.
- `emulate(leaf, subleaf)`:
  - `0x0000_0000`: host leaf 0 (real vendor string) with `EAX = min(host, 0x0D)`.
  - `0x0000_0001`: host leaf 1 with `ECX[31] = 1` (hypervisor present) and `ECX[5] = 0` (no VMX).
  - `0x4000_0000`: `EAX = 0x4000_0001`, `EBX = ECX = EDX = "Hvos"` (0x736f7648), i.e. signature `"HvosHvosHvos"`.
  - `0x4000_0001`: `EAX = "HV#1"` (`u32::from_le_bytes(*b"HV#1")` = 0x3123_5648), `EBX = ECX = EDX = 0`.
  - `0x4000_0002..=0x4FFF_FFFF`: all zero.
  - `0x8000_0001`: host leaf with `ECX[2] = 0` (no SVM).
  - Anything else: host CPUID passthrough.
- `VMEXIT_MSR`: `cpuid::handle_msr` allows rdmsr of `0x10` (TSC), `0xC000_0080` (EFER), `0xC000_0100`/`0101`/`0102` (FS/GS/KERNEL_GS base) from the VMCB; other reads and every wrmsr inject `#GP(0)` without advancing `RIP`.

## 4. `dom0>` Commands & Gate Expectations (`8.4`)
- `cpuid`: queries leaf `0x4000_0000` and prints `cpuid: leaf=0x40000000 sig=HvosHvosHvos max=0x40000001`.
- `vm-create irq-echo [name]`: creates a `domU` with an IDT entry for vector `0x40`, binds an event channel with `dom0` (`vector = 0x40`), offers a 4 KiB `hvchan` grant page at `0x0008_0000`, and executes `sti; hlt` in a loop.
- `irq-ping <id> <text>`: maps `<id>`'s grant page, writes `<text>` into `hvchan`, fires `Hc::EventSend(id)` to inject vector `0x40`, runs `<id>` with `Hc::DomUnpause` (bounded slices; it yields on `hlt`), reads the reply, unmaps the grant page, and prints `irq-ping reply: irq-echo: <text>`.
