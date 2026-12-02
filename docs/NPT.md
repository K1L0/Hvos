# Batch 3 reference: nested paging, own-address-space guests, intercepts
(AMD APM vol.2 ch.15; facts from memory, verified by gates under KVM. Report conflicts with evidence.)

## Nested paging (NPT)
- Enable: VMCB NESTED_CTL (0x90) bit0 = 1; NESTED_CR3 (0xB0) = host physical address of the NPT PML4.
- With NPT the guest CR3 is a GUEST-physical address, and the guest's own page-table walks go through the NPT.
- NPT entries use the ordinary x86-64 4-level format: P=bit0, RW=bit1, US=bit2 (MUST be 1), NX=bit63, LARGE=bit7 at
  PDPT (1 GiB) and PD (2 MiB). Intermediate entries: phys|P|RW|US. Guest page tables use the same format (reuse `npt`).
- Nested page fault: exit code 0x400 (EXIT_NPF). info1 = error code: bit0 present, bit1 write, bit2 user, bit3 reserved,
  bit4 fetch, bit32 fault on final address, bit33 fault during guest page-table walk. info2 = faulting GUEST-physical address.
  `svm_defs::NpfInfo::decode(info1, info2)` already exists.
- ASID must be nonzero (we use the domain id). TLB_CTL = 1 flushes everything (this CPU: flush_by_asid = false).
  Keep VMCB CLEAN = 0 (reload all state every VMRUN).

## Guest state for a guest with its OWN address space (no sharing with the host)
- CR0 = 0x8005_0033 (PG|AM|WP|NE|ET|MP|PE), CR3 = guest-physical PML4, CR4 = 0x20 (PAE only), EFER = 0x1D00
  (LME|LMA|NXE|SVME: guest EFER.SVME must be 1), G_PAT = 0x0007_0406_0007_0406.
- Segments flat: CS ATTR_CODE64, ES/SS/DS ATTR_DATA, limit 0xFFFF_FFFF, base 0, selectors 0x08/0x10 (no GDT is needed).
  GDTR/IDTR base 0 limit 0. RFLAGS 2, DR7 0x400, DR6 0xFFFF_0FF0, CPL 0. FS/GS/TR/LDTR etc.: keep the `vmsave` snapshot.
- Guest memory map used by all Batch 3 guests: RAM = GPA 0..1 MiB (256 contiguous host frames). Code at 0x1000.
  Guest page-table pool 0x2000..0x80000 (bump allocated; root = 0x2000). Stack top 0xF0000 (unused by payloads).
  Guest page tables identity-map VA 0..1 GiB with 2 MiB pages. The NPT maps ONLY GPA 0..1 MiB.
  So a guest access to 0x1000_0000 is a nested page fault with info2 = 0x10000000.
- dom0 (`--features dom0`, Batch 5/12) differs: its RAM is 32 MiB (8192 contiguous host frames, GPA `0..0x0200_0000`, was 2 MiB). GPAs at or above `0x0200_0000` are unmapped until dom0 maps a foreign grant page there (`FOREIGN_GPA = 0x0200_0000` in `crates/dom0-rt/src/shell.rs`, was `0x0020_0000`); the first such map allocates one NPT page-table frame, recorded in dom0's allocs. See docs/DOM0.md for dom0's internal layout.
- Linux guests (Batch 10/12) have 64 MiB of RAM (`LINUX_GUEST_RAM_BYTES`), identity-mapped in the NPT by `DomLoadLinux`; the vLAPIC (`0xFEE0_0000`) and IOAPIC (`0xFEC0_0000`) pages are deliberately left unmapped so accesses trap as `#NPF` (docs/ACPI_IRQ.md).

## Intercept details
- IOIO (0x7B): `svm_defs::IoioInfo::decode(info1, info2)`; info2 = next RIP (use it). OUT: data = guest RAX low `size` bytes.
  IN: result goes to RAX low `size` bytes (8/16-bit keep the upper bits; 32-bit zero-extends). REP/string forms: unsupported (Fatal).
  Unknown port: IN returns all ones for the size; OUT is logged and ignored.
- MSR (0x7C): info1 = 0 rdmsr, 1 wrmsr. MSR number = guest ECX. rdmsr result EDX:EAX is written zero-extended into the
  VMCB RAX and regs.rdx. wrmsr data = EDX:EAX. Advance RIP with NextRIP (requires nrips; if not available print
  "[p3] needs nrips" and stop the stage as Fatal).
- Test-only hypercall 0x7f00 "report": prints "[hc] report 0x{rdi:x}" and returns. It is NOT part of hv-abi.

## Hypercall ABI (Batch 3.5)
- VMMCALL; number in RAX, arguments RDI, RSI, RDX, R10, R8; result in RAX (negative = -errno, see hv-abi).
- Must be issued at CPL 0; from CPL != 0 inject #GP(0) (`svm_defs::event_inj(13, EVT_EXCEPTION, Some(0))` into EVENT_INJ,
  do not advance RIP). This path has no automatic test yet.

## Log hygiene (earlier gates still run these code paths)
- New log lines must NEVER contain the substrings "UNHANDLED", "KERNEL PANIC" or "[exc] #".
  Use "unexpected exit" for stage-internal errors.
- Phase 3 runs only when NPT is available (KVM). Under plain QEMU print "[npt] unsupported, skipping Phase 3" and continue.
- Phase 3's SVM shutdown line is "[svm] p3 disabled (efer=0x...)" (gate 2.8 greps the exact text "[svm] disabled").
- main.rs: call hv::phase3(hhdm) after hv::phase2 returns and BEFORE the final qemu_exit(0x10).
- Existing Phase 2 behavior, log lines and gates must not change.
