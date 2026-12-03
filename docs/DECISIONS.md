# Decisions
- 0.1: no default [build] target in .cargo/config.toml; xtask passes --target explicitly.
- 0.1: toolchain channel is "nightly" (unpinned). Pin to a dated nightly once Batch 1 builds.
- Every new host-testable crate must be added as a line in scripts/host-crates.txt.
- Environment: WSL2 Ubuntu 24.04, repo at ~/hvos. KVM availability: unknown (check /dev/kvm).
- 0.3: Limine branch is v11.x-binary (newest `v*-binary` head per `git ls-remote`, commit 5be26a7).
  boot/limine.conf syntax must match that release's CONFIG.md.
- 1.2: limine crate is 0.6.5 (latest per `cargo search`; card said 0.5 but API changed in 0.6.x).
  Real API (0.6.5): `limine::BaseRevision::{new,is_supported,actual_revision}` (MAX_SUPPORTED=6);
  `limine::request::{HhdmRequest,MemmapRequest}::{new,response}`; `limine::{RequestsStartMarker,
  RequestsEndMarker}::new`. Card's "MemoryMapRequest" is actually `MemmapRequest`.
  `HhdmRespData{offset}`; `MemmapRespData::entries()->&[&memmap::Entry]`; `memmap::Entry{base,length,type_}`.
  Statics use `#[used]` + `#[unsafe(link_section=".requests")]` (edition 2024 unsafe wrapper).
- ENV: host CPU is AMD Ryzen 9 7900X (AMD-V). Phase 2 must use SVM (VMCB, VMRUN, NPT), NOT Intel VMX.
  xtask --kvm currently adds "+vmx"; change to "+svm" on AMD hosts when Batch 2 starts.
- 1.4: x86_64 crate is 0.15.5 (card said 0.15). Real API differs from the card's sketch:
  * IDT handlers take `InterruptStackFrame` BY VALUE (no `&InterruptHandlerFrame` type exists in 0.15.5).
  * Install handlers with the SAFE `Entry::set_handler_fn(fn)` (not `set_handler_addr`, which is unsafe
    and takes a `VirtAddr`). `set_stack_index` is UNSAFE and lives on `EntryOptions` (chain it off
    `set_handler_fn(...)`).
  * Field types: `breakpoint`/`invalid_opcode` = `Entry<HandlerFunc>` (non-diverging),
    `general_protection_fault` = `Entry<HandlerFuncWithErrCode>`, `page_fault` = `Entry<PageFaultHandlerFunc>`;
    only `double_fault` = `Entry<DivergingHandlerFuncWithErrCode>` (-> !). So #UD/#GP/#PF handlers must be
    non-diverging in signature (call `qemu_exit` as the last stmt) even though they never return.
  * Segment regs: trait is `Segment` (NOT `SegmentRegister`); `load_tss` is in `instructions::tables`
    (NOT `segmentation`). Import: `x86_64::instructions::segmentation::{CS,DS,ES,SS,Segment}` +
    `x86_64::instructions::tables::load_tss`.
  * `serial_println!` builds its format string via `concat!`, so inline captures (`{frame:#?}`) do NOT
    compile; use positional args (`{:?}`, frame) instead.
- 1.6: `crates/mm` must be a workspace member for `cargo test -p mm` to resolve; added `crates/mm` to
  the root `Cargo.toml` members (not in the card's Files list, so recorded here per AGENTS.md).
- 1.7: `mm::frame_alloc::BitmapFrameAllocator::new` now takes `&'a mut [u64]` (was `&'a mut Vec<u64>`)
  so the kernel can back it with a `static mut [u64; 131072]` bitmap (no heap exists yet at init time,
  so a `Vec` cannot be allocated). Existing mm tests still pass via `&mut Vec<u64>` -> `&mut [u64]`
  deref coercion. (mm crate is not in the card's Files list; recorded here per AGENTS.md.)
- 1.8: Limine RSDP request (real API, limine 0.6.5): `limine::request::RsdpRequest::new()` (const);
  response `RsdpResponse = Response<RsdpRespData>` where `RsdpRespData{address: *mut ()}`.
  `response()` -> `Option<&Response<...>>`; deref to `.address`. WARNING in the crate: base revision 3
  returns a PHYSICAL address, other revisions a VIRTUAL (HHDM) address — `acpi::list_tables` normalizes
  with `if addr < hhdm { addr += hhdm }`. CPUID via `core::arch::x86_64::{__cpuid, __cpuid_count,
  CpuidResult}` (no extra crate; the return type is the struct `CpuidResult{eax,ebx,ecx,edx}`,
  NOT a tuple). NOTE: on this toolchain (nightly 1.102, target x86_64-unknown-none) `__cpuid`/
  `__cpuid_count` are SAFE intrinsics — do NOT wrap them in `unsafe` (triggers `unused_unsafe`).
  `rdmsr` via inline asm (still needs `unsafe` + SAFETY comment).
- 2.0: --kvm uses -cpu host (AMD host).
- 2.1: crates/svm-defs/tests/layout.rs is intentionally NOT rustfmt-clean (long lines) and is
  sha256-pinned in gate-2.1.sh. This rustfmt nightly (1.12.0) does NOT support the `exclude`
  config option, so `cargo fmt --all` reformats it and breaks the pin. After EVERY `cargo fmt --all`,
  restore the fixed test files from the stage commit: `git checkout ecfd160 -- crates/svm-defs/tests/layout.rs`.
  (contig.rs / frame_alloc.rs are already rustfmt-clean, so only layout.rs actually changes.)
- 2.3: gate-2.3 forbids any `[exc] #` line, but the 1.4 IDT breakpoint self-test (`int3`) prints
  `[exc] #BP` by default. Made that self-test opt-in via a new `selftest-bp` kernel feature (off by
  default), matching the existing `selftest-ud`/`selftest-df` pattern. GDT/TSS/IDT init still runs
  unconditionally (the IDT must be live); only the `int3` + "IDT breakpoint ok" print are gated.
  NOTE: re-running gate-1.4 now requires `--features selftest-bp` (it is a done task; not re-run).
- BATCH2: SVM (AMD) hypervisor. Gates run under plain QEMU TCG (SVM emulated, no NPT) except 2.7B and 2.9 (KVM).
  Reference facts: docs/SVM.md. VMCB layout is pinned by crates/svm-defs/tests/layout.rs (fixed).
- 2.7: nested KVM reports VMEXIT_INVALID as 0xffffffff (low 32 bits); SvmVcpu::run() normalizes to EXIT_INVALID.
- 2.5: gate-2.5 now expects the first CPUID exit line; card 2.6 removed the "vmrun returned"/"first exit seen" lines it used to check.
- 2.7: AUTORUN requires shared exit-code normalization. Extend the card's Files list to
  crates/svm-defs/src/lib.rs and crates/arch-x86_64/src/svm/{run,exit}.rs, with unit tests
  inside lib.rs; fixed tests remain untouched. Baseline inspection found neither read normalized.
  Normalize any exit whose low 32 bits are all ones to EXIT_INVALID, preserving other codes.
- 2.9: gate passed under KVM (verified by ci.sh). Marked done by a human after the AUTORUN run stopped on an over-strict
  "expected first failure" self-check (2.8 had already been completed earlier).
- 3.0: include Cargo.lock in the card's allowed files for Cargo's local workspace-package registration.
  The npt crate has no dependencies; host-crates.txt receives only the card-required npt line.
- 3.1: include Cargo.lock for workspace registration. Translation rejects host-address overflow before
  physical-memory access; GPA validation retains the card's specified ordering.
- 3.2: include Cargo.lock for workspace registration. Version components use the documented 16-bit
  packing; callers must keep hv version within 16 bits for an unambiguous inverse.
- 3.3: include Cargo.lock for kernel path dependencies. Own-address-space setup reuses the Phase 2
  snapshot then overwrites only required guest fields; Phase 2 setup stays unchanged. RIP fallback
  is restricted to shared host mappings; NPT guests require a valid NRIP for instruction advancement.
- 3.5: hv.rs build_guest is now pub(crate), takes an ASID and returns (vcpu, ram_hpa, extents, npt) so domain.rs reuses the 3.3 layout. dispatch takes hhdm as an extra arg (guest reads need it).
- 3.5: CPL read as the low byte of u16_at(OFF_CPL). The CPL != 0 -> #GP(0) path is untested (no automated test yet).
- 3.6: Phase 3 marker printed after p3 disabled line; ABI.md GPA map documented. No new files touched.
- 4.1: serial::init FCR 0xC7 -> 0x01. 0xC7 reset the RX FIFO, discarding the first 16 scripted input bytes that QEMU
  had already queued during boot (gate input lost "hello world"). 0x01 enables the FIFO without clearing. QEMU 8.2.2 accepts input-path.
- 4.2: Cargo.lock updated for hvsh path dependency. shell sink reuses arch_x86_64::serial::Serial (already maps \n to \r\n). cpu::brand(&mut [u8;48]) -> Option<&str> shared with cpu::report.
- 4.3: Domain gains name/payload/status (Ready|Halted|Died) next to hv_abi::DomState; Domain::create takes an explicit ASID, Domain::new kept for stage_sched. Domain table is a spin::Mutex<DomTable> (unsafe impl Send, single CPU) in shell.rs.
- 4.3: sched::run_selected(hhdm, doms, only) runs Ready domains (optionally one id) and returns false if none; sched::run wraps it. hv::hhdm() (cfg shell) exposes the HHDM offset so main.rs is unchanged.
- 4.3: build_guest panics on OOM, so vm-create pre-checks free frames >= 320 (256 RAM + tables + VMCB) and returns "out of memory". Shell enables SVM only if npt && nrips (hypercalls need nRIP); disabled on quit.
- 4.4: sched.rs also edited (not in card Files): run_until_switch prints "[npf] gpa=.. present=.. write=.. fetch=.." on EXIT_NPF before returning Fatal, because gate-4.4 expects "[npf] gpa=0x10000000" from a vm-run of npf. Domain teardown: mem3::Recorder logs allocations (frames, contiguous flag), RecTables replaces HostTables in build_guest, mem3::free_all panics on any free error; vm-kill = Domain::destroy.
- 4.5: docs only (SHELL.md 'Try it' section); gate-4.5 passed with no code changes, so no shell.rs fixes were needed.
- 5.1: CPL!=0 VMMCALL logs "[svm] guest exception vec=13 ..." in hypercall::dispatch at injection; sched maps EXIT_SHUTDOWN to Fatal ("guest shutdown (triple fault)"). nr_domains = non-Died domains of last sched run (min 1). total/free pages = frame allocator totals (same as shell sys-info). selftest runs via hv::selftest_cpl after phase3 (own svm enable/disable).
- 5.2: hypercall-managed domains live in `domain::TABLE` (ids from 2; 1 is dom0). shell.rs keeps its own table (not in card Files); both share `Domain`, `sched`, `mem3::Recorder`. The calling domain is outside the table while it runs.
- 5.2: `DomUnpause` runs the child synchronously to halt/death (cooperative; yields continue it) via `sched::run_to_end`; no preemption.
- 5.2: `DomCreate` RAM is backed by max(mem_pages,256) pages (guest layout needs 1 MiB), mapped 4K; `hv::try_build_guest` is fallible and frees partial allocations. Adds dep elf64 to kernel.
- 5.3: dom0-rt hello child is embedded as global_asm flat blob (.rodata.hello); xtask iso appends module_path to the staged limine.conf (boot/limine.conf is unchanged, so default boots are unaffected).
- 5.4: limine 0.6.5 names the module request `ModulesRequest` (response `.modules() -> &[&File]`, `File::path()/data()`). It lives in boot.rs (all Limine requests are there; main.rs has none), gated by `cfg(feature="dom0")`, so boot.rs is added to the card's Files. elf64 dep already present. `hv::boot_dom0` reuses `Domain::try_create_empty` (512 pages, 4K NPT leaf, guest PT identity 0..1GiB from build_guest_in) and runs dom0 with `sched::run_to_end`.
- 5.5: docs only (DOM0.md 'Try it', ABI.md dom0 GPA layout); no code fixes needed.
### 6.0 — LAPIC MMIO mapping & host `RFLAGS.IF` across `VMRUN`
- Limine's HHDM leaves page-directory entry 503 (`0xFEE0_0000`) unmapped; `lapic::map_mmio` installs a 2 MiB uncached (`PWT|PCD|NX`) PDE and invalidates the TLB.
- With `INT_CTL_V_INTR_MASKING` enabled, AMD SVM samples host `RFLAGS.IF` at `VMRUN` to gate physical interrupts in guest mode; `sched.rs` enables `IF=1` (`sti`) immediately before `d.vcpu.run()` and clears it (`cli`) after.
- 6.1: sched.rs starts the LAPIC timer in run_selected/run_to_end/run_rr via a nesting counter (stop only when the outermost loop ends). EXIT_INTR sets a PREEMPTED flag; run_to_end(hhdm, d, Some(n)) returns false and leaves the child Ready (state Paused) after n preempted slices. DomUnpause budget = 16; returns Ok(0). run_to_end now returns bool (hv.rs callers pass None).
- 6.2: dom0-rt `shell` feature = ["dep:hvsh"] (hvsh optional, no unused-dep warning in default build). shell.rs uses extra dom0 staging GPAs 0x0019_2000 (DomInfo[8]) and 0x0019_3000 (ConsoleRead buf); npf/spin payloads live in shell.rs asm, hello reuses main.rs symbols. Default name is chosen by the hypervisor ("d<id>") and read back via DomList.

### 6.3 — Leading `\r\r\r` in `dom0-shell` scripted gates
- Per `docs/SHELL.md`, QEMU serial `--input` scripts must begin with `\r\r\r` so early bytes injected before UART initialization do not truncate the first command (`help` -> `elp`). Updated `gate-6.3.sh` and `gate-6.4.sh`.
- 6.4: dom0-rt Console is now line-buffered (flush on \n, full buffer, before ConsoleRead and Shutdown); hypervisor prefixes every ConsoleWrite with "[hc] (dN) ", so per-char writes split gate strings. Only shell.rs changed.
- 6.5: docs only (DOM0.md, ABI.md); no new decisions.
- 7.0: Hc 22..=25 + GrantMapReq added to hv-abi; kernel stubs return NoSys until 7.1. No new decisions.
- 7.1: card said `owner.npt.translate(&mut HhdmMem ..)`, but HhdmMem is gmem::PhysMem not npt::TableMem; used mem3::HostTables (translate/unmap_4k) and mem3::RecTables (map) instead. Offer.hpa is resolved at GrantOffer time.
- 7.1: mapper NPT table frames come from mem3::Recorder and are appended to mapper.allocs (freed on its destroy; never freed for dom0, which is not destroyed). cleanup_domain runs at start of dom_destroy; shell.rs vm-kill and hv.rs teardown do not call it (not in card Files; no dom0 grants exist there).
- 7.2: hvchan ring keeps 1 byte free (head==tail means empty), so max framed payload is DATA_CAP-1-2 bytes; try_recv leaves the message queued on MsgTooLarge; added Channel::init_page and PAGE_SIZE helpers (card only named init_in_place/attach/from_page).
- 7.3: echo-svc is a hand-written asm blob (global_asm in dom0-rt shell.rs) implementing the hvchan ring protocol (magic/cap/head/tail, u16 LE prefix, wrap at 1984); dom0 uses hvchan::Channel. grant_ref tracked in Dom0Backend (mirrors the global monotonic counter from 1). Cargo.lock gets the hvchan->dom0-rt edge (generated).
- 7.4: grant::reclaim_tables frees empty intermediate NPT tables recorded in the mapper's allocs after GrantUnmap/cleanup_domain; otherwise dom0 kept one PT frame until its own destroy (mem drift of 1). Only frames recorded by grant map are freed; initial tables untouched.
- 7.5: docs-only; CHAN.md ring layout corrected to match hvchan (2x1984B rings in one page); ABI.md Grants section added.

- `console_write` tracks `LINE_START` and `LAST_DOM` so `[hc] (dN) ` prefixes only print at line boundaries or domain switches, keeping interactive keystroke echoes on one line.
- 8.0: Hc::EventBind=27/EventSend=28/VirqInject=29 + EventBindReq (8 bytes) added to hv-abi; kernel hypercall.rs returns NoSys for them until 8.2 (needs_privilege unchanged; 8.2 adds VirqInject check).
- 8.1: svm-defs names differ from card: OFF_INT_CTL(0x60)/OFF_INT_VECTOR(0x64)/OFF_INT_STATE(0x68), W3_*/EXIT_* (not INTERCEPT_*/VMEXIT_*). VINTR intercept is W3 bit 4 (APM), NOT bit 20 as the card says: W3_VINTR = 1<<4.
- 8.1: VMEXIT_HLT with guest IF=0 stays Outcome::Halt (legacy payloads end in hlt); with IF=1 it advances RIP, sets Domain.halted and yields (or resumes at once if pending_virq). Injection lives in sched::prepare_virq (no vcpu.rs exists).
- 8.2: event.rs table is `EVENTS` (not TABLE). EventBind(peer, vector) creates port peer->caller (caller receives `vector`), matching VIRQ.md; rebind of same pair updates vector. Send/VirqInject look up the target in domain::TABLE only (running caller is out of the table), so targeting the running caller itself or an out-of-table dom0 returns NoEnt. VirqInject is privileged (needs_privilege).
- 8.3: svm-defs already had EXIT_CPUID/W3_CPUID (and guest VMCBs already intercept CPUID+MSR in vmcb.rs); added alias VMEXIT_CPUID. CPUID/MSR handlers live in kernel/src/cpuid.rs, dispatched from sched::run_until_switch (Files: sched.rs, main.rs). Allowed rdmsr: 0x10, EFER, FS/GS/KERNEL_GS_BASE; others and all wrmsr inject #GP(0).
- 8.4: irq-echo guest builds its own GDT (0x84800) + IDT (0x84000) because iretq/gate delivery read CS from the GDT (VMCB GDTR is empty). ISR only sets a flag at 0x82000; the main loop (sti; hlt) serves the ring only when flagged. Reply scratch 0x81000. dom0 shell mirrors irq-echo grant refs in `irq` table (separate from echo-svc).
- 8.5: VIRQ.md corrected to match code (EVT_EXT_INTR, W3_VINTR=1<<4, HLT with IF=0 = finished, ports unidirectional with caller as receiver, 0x4000_0002.. zeros, all wrmsr #GP); ABI.md gained Batch 8 section.
- 9.0: virtio-defs::decode_pci_addr returns reg offset masked to dword (low 2 bits cleared); dom0-rt dep not added (not needed, not in card Files).
- 9.1: PciBus (crates/kernel/src/pci.rs) is per-domain; sched.rs handles EXIT_IOIO only for 0xCF8..=0xCFF (other ports still 'unexpected exit' as before; sched had no UART IOIO path). BAR0 is a 64-byte I/O BAR (mask 0xFFFFFFC0|1). Gate 9.1 is build-only; runtime test comes in 9.4.
- 9.2: virtqueue.rs is a pure RAM-slice walker (no Domain field; Domain has no ram_bytes, caller passes ram.len()). SplitVirtqueue::new(pfn, ram_len) rejects pfn 0 / footprint outside RAM; pop_chain consumes malformed chains (returns None); push_used returns Option<()>. mod virtqueue is #[allow(dead_code)] until 9.3 uses it.
- 9.3: virtio devices use fixed I/O bases 0xC000/0xC040 (PCI BAR0 relocation is not honored). Queue work runs synchronously in the QUEUE_NOTIFY write; blk ramdisk (64 KiB) is allocated lazily on first request; sched builds a guest-RAM slice from extent GPA 0 via HHDM (single contiguous extent assumed). pending_virq is overwritten when a device raises an IRQ.
- 9.4: virtio-test domU offers result page 0x80000 via GrantOffer (magic/blk_ok/con_ok/readback); dom0 maps it, prints results, then DomDestroy. Only shell.rs changed.
- 9.5: docs-only; VIRTIO.md rewritten against pci.rs/virtio.rs/virtqueue.rs/shell.rs (host bridge 8086 only, pci-ls lists 3 lines, features=0, no relocation); ABI.md gained Batch 9 section.
- 10.0: BootParams lacked trailing pad (size 3820); added _pad9 [u8;0x114] in linux-boot/src/lib.rs. Cargo.lock updated by adding linux-boot dep to kernel.
- 10.1: uart16550.rs per-domain COM1 emulation; sched.rs IOIO handles 0x3F8..=0x3FF plus ISA stubs (0x20-21, 0xA0-A1, 0x40-43, 0x61, 0x80: read 0, write ignored); uart.flush on HLT-with-IF=0 Halt.
- 10.2: linux_loader.rs derives hhdm via `KernelFrames.phys_to_virt(0)` (hv::hhdm() is shell-gated); RAM grows by one extra 4K-leaf extent at GPA=current size, recorded in dom.allocs. `Domain` unchanged.
- 10.3: DomLoadLinux is dom0-only (needs_privilege); target must be Ready and not Running (else Busy). After load it sets built=true, state=Paused like DomBuild so DomUnpause can run it. Loader errors map via Errno::from_i64 (fallback Inval).
- 10.4: card Files names crates/xtask/src/main.rs, but xtask lives at xtask/src/ (iso.rs builds dom0-rt). Generator for target/linux-guest/{bzImage,initramfs.cpio} added to xtask/src/iso.rs (--dom0-shell path, before dom0-rt build); dom0-rt shell.rs include_bytes! them (path ../../../target/linux-guest/). Guest startup_64 machine code hand-assembled (GNU as intel syntax, verified with objdump) and embedded as a byte array.
- 11.0: Vlapic ISR/IRR bits indexed by vector>>5; tick() sets ISR bit directly on delivery (no IRR/TPR priority yet). mmio_read of ISR/IRR requires 16-byte-aligned offsets, unknown regs read 0 / ignore writes. TPR masked to 8 bits, ID to bits 31:24. kernel dep on vlapic is unused until 11.2 (cargo warns, harmless).
- 11.1: msr::handle_msr replaces cpuid::handle_msr in sched.rs (cpuid.rs untouched, its handle_msr/read_msr are now dead code). TSC (0x10) and EFER stay read-only: wrmsr to them still injects #GP(0) without advancing RIP, as before. Synced MSRs (STAR/LSTAR/CSTAR/SFMASK/FS/GS/KERNEL_GS_BASE): VMCB is authoritative on rdmsr, wrmsr updates both GuestMsrs and VMCB. Other MSRs: read 0 / write ignored (previously #GP). kernel is bin-only so the msr.rs unit test does not run on host.
- 11.2: vLAPIC MMIO #NPF emulation lives in sched.rs (decode_mov + handle_vlapic_mmio); reads instruction at RIP as identity-mapped GPA via extents.translate (15 bytes), no 66/F2/F3 prefixes, undecodable -> existing fatal NPF path. tick(1) is called once per EXIT_INTR and per EXIT_HLT with IF=1; tick sets ISR directly so guest EOI via MMIO clears it. No host unit tests for decode_mov (kernel is no_std target; gate is build-only).
- 11.3: Hc::DomConsoleInput = 32 (31 stays Shutdown). Handler lives in hypercall.rs `dom_console_input`; target looked up in domain::TABLE (or the caller itself); push_rx full -> Errno::Inval; RX vIRQ 0x24 set + halted cleared only if IER bit0.
- 11.4: bzImage-sh guest is hand-assembled (GNU as, intel syntax, 620 bytes, STARTUP_64_SH in xtask/src/iso.rs). The identity map from linux-boot does not cover 0xFEE0_0000, so the guest adds PDPT[3] -> PD@0x22000 with a 2 MiB PS|PCD|PWT|RW|P entry; IDT@0x20000, tick counter@0x21000, line buffer@0x21100. vm-linux-sh uses cmdline "... hvos.shell=1" and feeds "uname\nticks\npoweroff\n" before DomUnpause (RX FIFO is polled, IER stays 0).
- 11.5: docs-only. Audit found `cargo xtask iso --dom0-shell` overwrites target/linux-guest/{bzImage,bzImage-sh,initramfs.cpio}, so dropping custom images there is not yet usable; needs a xtask change (skip existing files) by a human/new card. Documented in docs/LINUX_GUEST.md section 6.
- 12.0: domU Linux RAM is really set by LINUX_GUEST_RAM_BYTES (crates/linux-boot/src/lib.rs, was 16 MiB, not 32) + PD_ENTRIES in crates/kernel/src/linux_loader.rs (identity map); raised to 64 MiB / 32 PD entries there (extra file crates/linux-boot/src/lib.rs). shell.rs CHILD_PAGES stays 256 (loader grows RAM). dom0 now 8192 frames (hv.rs), stack top 0x1FF0000 (dom0-rt main.rs); FOREIGN_GPA moved 0x200000 -> 0x200_0000 (just above dom0 RAM). Custom initramfs is copied to target/linux-guest/initramfs.cpio (name shell.rs embeds; card said .cpio.gz). dom0 staging buffers (0x190000) unchanged. linker.ld needs no change (ELF at 0x10000, no RAM size in it).
- 12.1: leaf 0x4000_0000 left unchanged (EAX=0x4000_0001, "Hvos"): card asks for EAX=0x4000_0010 and "hvos", but gate-8.4 greps "sig=HvosHvosHvos max=0x40000001". Leaf 0x4000_0010 (2.5 GHz TSC, 1.0 GHz bus) is served anyway; a human should decide whether to update gate-8.4 + the leaf.
- 12.1: host test build: kernel Cargo.toml test=false removed; main.rs gates no_std/no_main and all modules except cpuid with cfg(test); PitCh2 lives in cpuid.rs, Domain.pit field, sched.rs routes ports 0x40..=0x43/0x61/0x70..=0x71/0x80 to it (other legacy ports read 0).
- 12.2: COM1 RX is still raised as vector 0x24 in hypercall.rs (not in card Files); sched.rs prepare_virq remaps 0x24 to ioapic.route_gsi(4) when unmasked, else keeps 0x24. PIC ports 0x20..=0x21/0xA0..=0xA1 now go to Domain.pic instead of PitCh2 (which read 0); no IRQ delivery from the PIC yet.
- 12.3: also edit crates/kernel/src/linux_loader.rs (3 lines: build + put ACPI blob at 0xE0000); BootParams `_pad3` split into `acpi_rsdp_addr` (0x70) + 8-byte pad.
- 12.3: E820 kept at exactly 3 entries (RAM / ACPI 0xE0000..0xF0000 / RAM) because the synthetic guest in xtask checks e820_entries == 3 (gate-10.4); old reserved entry becomes a hole.
- 12.4: ROOT CAUSE of "uncompression error": dom0-rt staging GPAs (0x0019_0000..0x0019_5000) sat inside dom0 .rodata, which now holds ~4 MiB of embedded guest images; dom0 writes (SysInfo/DomList/LinuxLoadReq/console buf) corrupted bzImage-real pages 373/374/376/378 before DomLoadLinux copied it. Also edit crates/dom0-rt/src/main.rs: staging moved to 0x0100_0000.. (above image, below stack 0x1FF0000); docs/ABI.md+DOM0.md updated.
- 12.4: also edit crates/arch-x86_64/src/lapic.rs (add `set_initial_count`): the host tick (16 ms) is slower than guest HZ=250, so sched.rs shortens it once a guest programs PIT ch0; PIT ch0 IRQ0, vLAPIC timer and ACPI PM timer (port 0x608) are all TSC-timed (TSC_KHZ) in sched.rs/cpuid.rs; CPUID masks TSC-deadline.
- Fix 12.4 regression of 11.4: linux_loader honours pref_address only when nonzero (synthetic bzImages leave it 0); xtask/src/iso.rs STARTUP_64_SH vLAPIC ICR 1 -> 0x100000 (vLAPIC now counts in TSC time; ICR=1 livelocked the tick handler).
- 12.5: docs-only. Also edited docs/CHAN.md (chan-ping foreign GPA 0x0020_0000 -> 0x0200_0000 = FOREIGN_GPA, stale after 12.0). docs/NPT.md had no dom0 RAM text, so a dom0/Linux-guest memory paragraph was added. Fixed stale dom0 stack (0x18_0000 -> 0x01FF_0000) in ABI.md.
- 13.0: also edit crates/kernel/src/main.rs (one call `cpuid::host_init()` before phase2). Host kernel is soft-float, so only guest FPU state needs switching: sched.rs run_until_switch wraps each slice in Domain::fpu_load/fpu_save (XSAVE with host XCR0 mask, FXSAVE if no XSAVE). Guest XCR0 is limited to x87|SSE|AVX; XSETBV exits validated in sched.rs (#UD w/o CR4.OSXSAVE, #GP on bad index/value/CPL); AVX-512/PKU/XSAVES hidden in CPUID. TSC calibrated by PIT ch2 (CPUID 0x15/0x16, then 2.5 GHz as fallbacks); OSXSAVE cleared in new guests' VMCB CR4.
- 13.1: also edit crates/linux-boot/src/acpi.rs (MADT: two PCI-style Interrupt Source Overrides, bus 0 IRQ 10/11 -> GSI 10/11, flags 0xF = active-low level; MADT_LEN 74 -> 94 and its unit test). virtio INTx wiring: GSI 10 = virtio-blk, GSI 11 = virtio-console (pci.rs BLK_GSI/CONSOLE_GSI); sched.rs maps the device's raised vector to its GSI and injects only the vector programmed in IOAPIC (pending_virq), masked/unprogrammed = no interrupt (previously fixed 0x41/0x42 were injected).
- 13.1: CONFLICT left for 13.2: PCI Interrupt Line (0x3C) stays 0x41/0x42 because gate-9.4 pins `pci-ls ... irq=0x41/0x42` and gates are frozen; Linux therefore sees line != GSI. 13.2 must reconcile (needs a human call on gate-9.4).
- 13.2: also edit crates/kernel/src/linux_loader.rs (one call `dom.pci.set_linux_irq_lines()`) and xtask/src/iso.rs (LINUX_CONFIG gains BLOCK/PCI/PCI_DIRECT/VIRTIO*/VIRTIO_PCI_LEGACY/VIRTIO_BLK/VIRTIO_CONSOLE: the old kernel had no PCI or virtio; REAL_INIT polls /sys/bus/virtio/devices/*/device for 0x0002+0x0003). Conflict from 13.1 resolved: PCI Interrupt Line is GSI 10/11 only for DomLoadLinux domains; synthetic domains keep 0x41/0x42 so gate-9.4 `pci-ls` is unchanged.
- 13.2: also edit crates/linux-boot/src/acpi.rs: FADT now names a DSDT (36-byte AML: Scope(\_SB){Device(PCI0){_HID PNP0A03,_UID,_BBN}}) and PM1a event/control blocks (ports 0x600/0x604, unclaimed -> read ones). Needed because with CONFIG_PCI (a) a DSDT-less FADT oopsed in acpi_tb_load_namespace (dsdt_index = -1), (b) zero PM1 blocks stopped the ACPICA interpreter, which left PCI INTx unroutable ("can't find IRQ for PCI INT A"), and (c) no PCI0 root = no bus scan. HW_REDUCED_ACPI was tried and rejected (drops the PM timer, TSC calibration fails). Guest logs "PCI INT A: no GSI" (no _PRT) and falls back to the Interrupt Line = GSI 10/11. ISR set + route_gsi on used-ring push already existed from 13.1 (virtio.rs/sched.rs); unchanged. IRQ delivery to a real driver is first exercised by 13.3.
- 13.3: disk = ONE extra field pair on LinuxLoadReq (disk_gpa/disk_len, 56 -> 72 B; hv-abi test + ABI.md/LINUX_GUEST.md updated) so the existing virtio-blk (0xC040) serves a read-only ext2-format image (CONFIG_EXT4_FS mounts it) instead of its 64 KiB ramdisk. Backing frames come from a mem3::Recorder, are copied from dom0 RAM, never mapped into the guest NPT, and are appended to dom.allocs (freed by Domain::destroy). Also edit crates/hv-abi/src/lib.rs, crates/dom0-rt/src/shell.rs (3 LinuxLoadReq sites; vm-linux-real passes the disk), crates/kernel/src/{hypercall,linux_loader}.rs, docs/ABI.md, docs/LINUX_GUEST.md. Image built with host `mke2fs -d` in xtask (build-linux-guest).
- 13.3: also edit crates/linux-boot/src/acpi.rs again: the DSDT PCI0 device gains a static _PRT (slot 1 INTA -> GSI 11 console, slot 2 INTA -> GSI 10 blk). Without it Linux used legacy ISA IRQ 10 (8259 path, no PIC delivery) and the first real virtio-blk request (partition scan) waited forever for its interrupt. Scope PkgLength is now the 2-byte form (AML 36 -> 69 B). Also CONFIG_BLK_DEV=y added to LINUX_CONFIG: allnoconfig left CONFIG_VIRTIO_BLK unselectable, so no vda existed before.
- 13.3: ROOT CAUSE of the first virtio-blk hang: sched.rs builds the virtio RAM slice from extents.translate(0,total), which is None when RAM is two extents (DomCreate 1 MiB + ensure_ram's extra extent), so QUEUE_PFN was rejected (ram.len()==0) and no queue existed. Fix without touching sched.rs: hypercall.rs MAX_MEM_PAGES 2048 -> 16384 and vm-linux-real creates its domain with 16384 pages (64 MiB, one contiguous extent; ensure_ram becomes a no-op).
- 13.4: also edit docs/DOM0.md (one paragraph; the scope note requires it) and docs/PROGRESS.md. Only shell.rs changed in code (hypercall.rs untouched). `vm-linux-live` duplicates vm-linux-real's create/load (16384 pages, disk); vm-linux-real is unchanged. Loop: DomUnpause slice, retry held keystrokes via DomConsoleInput (Busy/full FIFO keeps them in a 64-byte hold), ConsoleRead host bytes, Ctrl-] (0x1D) detaches (guest left alive; `vm-kill <id>` destroys it), Dying => DomDestroy + "linux live guest exited cleanly". Bytes after Ctrl-] in the same 128-byte read chunk are dropped. Known limit: guest ttyS0 output is line-buffered by uart16550.rs (flush on newline), so the guest prompt and typed-character echo show only after a newline; not changed (outside card Files). MANUAL VERIFICATION PENDING (human): `cargo xtask iso --dom0-shell` then `cargo xtask shell`/`dom0-shell`; run `mem`, `vm-linux-live`, type `ls`, `uname` and the guest power-off command; confirm return to `dom0> ` and `mem` free unchanged; also test Ctrl-] detach then `vm-list`/`vm-kill`. Record the result here.

## Card 13.4 human verification (`vm-linux-live`)
- **Fix applied:** `crates/dom0-rt/src/shell.rs` (`vm_linux_live`) had `if npend + CHUNK <= LIVE_PENDING` (`128 <= 64`), which was always false and blocked `Hc::ConsoleRead`. Changed to `let avail = (LIVE_PENDING - npend).min(CHUNK); if avail > 0`.
- **Interactive session (KVM, `qemu-system-x86_64 -serial mon:stdio`):**
  - Baseline `mem`: `free=509724 total=8388608`.
  - `vm-linux-live` booted Linux 6.12.10 cleanly (`HVOS_REAL_LINUX_READY`, `HVOS_VIRTIO_PROBE_OK`, `HVOS_VDA_OK`) into BusyBox `ash`.
  - Live commands worked: `ls` printed rootfs directories (`bin dev etc init mnt proc root sys tmp`) and `uname -a` printed `Linux (none) 6.12.10 ... x86_64 GNU/Linux`.
  - `Ctrl-]` detached cleanly to `dom0>` (`[live] detached from d2 (guest still alive; vm-kill 2 to destroy)`), `vm-list` showed `2 linux paused 16384`, `vm-kill 2` destroyed it, and `mem` returned to `free=509724` (zero frames leaked).
- **Small quirks noted (non-blocking for 13.4):**
  - `uart16550.rs` line-buffers on newline, so typed characters echo after Enter and terminal CPR escape sequences (`^[[36;24R`) occasionally leak into the prompt line.
  - After `poweroff -f`, Linux unbinds `ttyS0` and enters a vector 36 (COM1 IRQ 4) storm (`call_irq_handler: 0.36 No irq handler for vector`) instead of staying halted; `Ctrl-]` + `vm-kill` cleanly recovers.
- **Gate:** `bash scripts/gate-13.4.sh` passes after the `shell.rs` fix.
- 14.0: card Files names crates/uart16550/src/lib.rs, which does not exist; the UART lives in crates/kernel/src/uart16550.rs, so that file is edited instead (plus sched.rs: prepare_virq drops stale COM1 vector 0x24 when uart.irq_pending() is false; shell.rs untouched).
- 14.1: also edit crates/kernel/src/virtqueue.rs (walker took a flat &mut [u8]; now takes virtio::GuestRam) and crates/gmem/src/lib.rs (+ in-file unit tests, since crates/gmem/tests is protected; host-testable `Extents::run`/`covers`, since kernel virtio.rs is not built under cfg(test)). Existing translate/copy_* unchanged. GuestRam (virtio.rs) copies per extent run through HHDM, so descriptors/rings/buffers may span adjacent or separate extents; no more extents.translate(0,total).
- 14.2: serve() no longer takes read_only; T_FLUSH (4, local const BLK_T_FLUSH since virtio-defs is not in Files) returns OK with no work (memory-backed). DEVICE_FEATURES stays 0, so F_RO and F_FLUSH are not advertised. Frozen marker printed by /init is HVOS_BLK_RW_OK (docs show it redacted). VIRTIO.md section 6 still says read-only; not in card Files.
- 14.3: also edit crates/kernel/src/domain.rs (doc comment only). virtio-vsock = slot 3, 1af4:1012, subsystem ID 0x0013 (virtio type 19; Linux's legacy driver takes the device type from the subsystem ID), BAR0 0xC081 (ports 0xC080..=0xC0BF), GSI 12 (MADT override + third DSDT _PRT entry; AML PkgLengths recomputed, unit test added), vector 0x43 for synthetic domains. Present in every domain, so pci-ls prints a 4th line (00:03.0 1af4:1012 unknown ... irq=0x43); gate-9.4 only greps the console/blk lines. IDs/constants are local to pci.rs/virtio.rs (virtio-defs is not in Files). Guest CID 3; the host echo service on CID 2 is stateless (REQUEST->RESPONSE, RW->same payload, CREDIT_REQUEST->CREDIT_UPDATE, SHUTDOWN/other->RST), payload <= 4096 per packet, at most 32 queued replies, event queue unused. LINUX_CONFIG also needs CONFIG_NET=y (VSOCKETS depends on it). BusyBox has no AF_VSOCK client, so build-linux-guest compiles a small C client with host `gcc -static` (VSOCK_PING_C in xtask/src/iso.rs) into the initramfs as /bin/vsock-ping; host gcc is now a build-linux-guest requirement. /init waits for virtio device type 0x0013, runs the client against CID 2 port 1234, and prints HVOS_VSOCK_OK after HVOS_BLK_RW_OK. VIRTIO.md/ACPI_IRQ.md not updated (not in card Files; 14.5 is the docs card).
- 14.4: app-hello.img built by build-linux-guest via shared build_ext2 (mke2fs -d); /init parses hvos.app= from /proc/cmdline right after HVOS_REAL_LINUX_READY, mounts /dev/vda rw, execs /mnt$app, syncs, umounts, poweroff -f. initramfs gains umount/sync applets. vm-app = vm-linux-real flow with app image/cmdline and no console script.
