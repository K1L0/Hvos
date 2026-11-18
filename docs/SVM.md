# SVM reference (AMD APM vol.2 ch.15): facts used by Batch 2
- Detect: CPUID 0x80000001 ECX bit2 = SVM. VM_CR (MSR 0xC0010114) bit4 SVMDIS=1 means firmware disabled SVM.
- Enable: set EFER (MSR 0xC0000080) bit12 SVME; write VM_HSAVE_PA (MSR 0xC0010117) = PA of a zeroed 4 KiB page
  BEFORE the first VMRUN. Disable: clear EFER.SVME.
- CPUID 0x8000000A: EBX = number of ASIDs. EDX bit0 NPT, bit3 NRIPS, bit5 VMCB clean, bit6 flush-by-ASID, bit7 decode assists.
- VMCB = one 4 KiB-aligned page. Control area 0x000-0x3FF, state-save area from 0x400. Offsets are pinned by the
  fixed tests in crates/svm-defs/tests/layout.rs. Segment record: sel u16 @+0, attrib u16 @+2, limit u32 @+4, base u64 @+8.
  Segment attrib is 12 bits: type 0-3, S 4, DPL 5-6, P 7, AVL 8, L 9, D/B 10, G 11.
- Instructions take rAX = physical address: VMRUN 0F 01 D8, VMMCALL 0F 01 D9, VMLOAD 0F 01 DA, VMSAVE 0F 01 DB,
  STGI 0F 01 DC, CLGI 0F 01 DD. If the assembler rejects a mnemonic, emit the bytes with .byte.
- VMRUN loads from the VMCB: ES,CS,SS,DS (hidden parts), GDTR, IDTR, EFER, CR0, CR2, CR3, CR4, DR6, DR7, RFLAGS, RIP, RSP, RAX, CPL.
  The same host state is saved to the VM_HSAVE_PA page and RESTORED AT #VMEXIT, including RIP and RSP: execution simply
  continues at the instruction AFTER vmrun, with host RSP and RAX (= VMCB PA) restored. There is NO separate exit entry point.
- NOT handled by VMRUN: all other GPRs (rbx,rcx,rdx,rsi,rdi,rbp,r8-r15) -> software saves/loads them.
  FS, GS, TR, LDTR, KernelGsBase, STAR, LSTAR, CSTAR, SFMASK, SYSENTER_* -> VMLOAD / VMSAVE.
- Run loop: clgi; vmload(guest); vmrun; vmsave(guest); stgi; then vmload(host) to restore host FS/GS/TR/etc.
  Host VMSAVE target must be a SEPARATE page from VM_HSAVE_PA.
- Exit: code at VMCB 0x70, EXITINFO1 0x78, EXITINFO2 0x80, nRIP 0xC8 (valid only with NRIPS).
  IOIO: info1 bits 31:16 port, bit0 IN, bit2 STR, bit3 REP, bits 6:4 = 8/16/32-bit size flags, info2 = next RIP.
  MSR: info1 0=read, 1=write. Exceptions: code 0x40+vector, info1 = error code, info2 = fault address for #PF.
  NPF (0x400): info1 = error code, info2 = guest physical address. Invalid VMCB: code = -1 (u64::MAX).
- VMRUN consistency (illegal -> exit code -1): EFER.SVME=0, VMRUN intercept not set, ASID=0, CR0.CD=0 with NW=1,
  CR0 bits 63:32 nonzero, EFER.LME && CR0.PG && !CR4.PAE, LME&&PG&&PAE&&!PE, CS.L && CS.D in long mode.
- Without nested paging (Batch 2) the guest CR3 is a HOST physical address: the guest shares the host page tables, GDT, IDT.
- NPT (later): normal x86-64 page-table format; P|RW|US (=7) is required (US must be 1); NX bit for no-execute.
- IOPM = 12 KiB (3 pages, bit per port, 1 = intercept). MSRPM = 8 KiB (2 pages, 2 bits per MSR: read, write).
  MSR ranges: 0-0x1FFF at 0x000, 0xC0000000-0xC0001FFF at 0x800, 0xC0010000-0xC0011FFF at 0x1000.
- QEMU TCG emulates SVM but not NPT. KVM needs kvm_amd nested=1 (yours is on).
