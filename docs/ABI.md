# ABI (single source of truth)
## Hypercalls
VMMCALL at CPL 0: RAX = number; RDI, RSI, RDX, R10, R8 = arguments; RAX = result.
CPL != 0 injects #GP(0) without advancing RIP (not yet automatically tested).
Results are nonnegative values or negative errno; unknown negative results decode as Inval.
ABI_VERSION = 1, HV_VERSION = 1. Version word = (ABI << 16) | HV; HV occupies 16 bits.

| Number | Name |
|---|---|
| 0 | Version |
| 1 | ConsoleWrite |
| 2 | ConsoleRead |
| 3 | SchedYield |
| 4 | SysInfo |
| 16 | DomCreate |
| 17 | DomBuild |
| 18 | DomUnpause |
| 19 | DomPause |
| 20 | DomDestroy |
| 21 | DomList |
| 22 | GrantOffer |
| 23 | GrantMap |
| 24 | GrantUnmap |
| 25 | GrantRevoke |
| 27 | EventBind |
| 28 | EventSend |
| 29 | VirqInject |
| 30 | DomLoadLinux |
| 31 | Shutdown |
| 32 | DomConsoleInput |
| 33 | DomSetViewport |
| 34 | DomSetFocus |
| 35 | DomSendInput |
| 36 | DomNetIo |
| 37 | HostNetIo |
| 38 | HostBlkIo |
| 39 | DomSetDisk |
| 40 | DomGpuMode |
| 41 | SmpInfo |
| 42 | DomSmpRun |
| 43 | DomSetCaps |
| 44 | DomClipboard |
| 45 | DomFileXfer |
| 46 | DomSetVcpus |
| 47 | DomClipboardOp |
| 48 | DomFileDiodeOp |
| 49 | DomSnapshotOp |
| 50 | DomPkgOp |
| 51 | DomTemplateOp |
| 52 | DomUsbOp |
| 53 | NetAttach |

Errno: Perm=-1, NoEnt=-2, NoMem=-12, Fault=-14, Busy=-16, Exist=-17, Inval=-22, NoSys=-38.
Reserved numbers decode to None; defining a number does not imply its handler is implemented.

## Structs
All structures use repr(C), little-endian integer fields and 8-byte alignment on x86_64.
Offsets below are bytes; buffers in calls are guest-physical addresses, never host pointers.

| Structure | Size | Fields in order (offset:type) |
|---|---|---|
| SysInfo | 104 | abi 0:u32, hv_version 4:u32, nr_cpus 8:u32, nr_domains 12:u32, total_pages 16:u64, pool_free_pages 24:u64, tsc_khz 32:u64, vendor 40:[u8;12], _pad 52:u32, brand 56:[u8;48] |
| DomInfo | 48 | id 0:u32, state 4:u32, flags 8:u32, nr_vcpus 12:u32, mem_pages 16:u64, cpu_time_ns 24:u64, name 32:[u8;16] |
| DomCreate | 40 | abi 0:u32, flags 4:u32, mem_pages 8:u64, nr_vcpus 16:u32, _pad 20:u32, name 24:[u8;16] |
| GrantMapReq | 16 | owner_domid 0:u32, grant_ref 4:u32, local_gpa 8:u64 |
| EventBindReq | 8 | peer_domid 0:u32, vector 4:u8, _pad 5:[u8;3] |
| DomBuild | 32 | domid 0:u32, kind 4:u32, src_gpa 8:u64, src_len 16:u64, load_gpa 24:u64 |
| LinuxLoadReq | 72 | dom_id 0:u32, disk_cap_mib 4:u32, bzimage_gpa 8:u64, bzimage_len 16:u64, initrd_gpa 24:u64, initrd_len 32:u64, cmdline_gpa 40:u64, cmdline_len 48:u64, disk_gpa 56:u64, disk_len 64:u64 |
| VcpuInfo | 32 | vcpu_id 0:u32, apic_id 4:u32, state 8:u32, nr_vcpus 12:u32, vmcb_pa 16:u64, rip 24:u64 |
| PkgHeader | 104 | magic 0:[u8;8], version 8:u32, flags 12:u32, allowed_zones_mask 16:u32, payload_len 20:u32, name 24:[u8;32], pkg_version 56:[u8;16], sha256 72:[u8;32] |
| PkgInfo | 96 | name 0:[u8;32], pkg_version 32:[u8;16], allowed_zones_mask 48:u32, payload_len 52:u32, sha256 56:[u8;32], owner_dom 88:u32, verify_count 92:u32 |
| PkgAudit | 32 | registered 0:u32, verified 4:u32, rejected 8:u32, removed 12:u32, total_bytes 16:u64, deny_count 24:u32, _pad 28:u32 |
| TemplateInfo | 80 | template_id 0:u32, mode 4:u32, cow_start_lba 8:u64, cow_sectors 16:u64, home_start_lba 24:u64, home_sectors 32:u64, cow_generations 40:u64, name 48:[u8;32] |

ImageKind (u32): Elf64=0, Flat=1. DomState (u32): Created=0, Running=1, Paused=2, Dying=3.
Padding must be initialized before copying a structure to a guest.
## GPA map
Batch 3 guest layout (all guests; NPT maps only GPA 0..1 MiB, 256 contiguous host frames):
- 0x0000_1000: guest code (payload entry).
- 0x0000_2000..0x0008_0000: guest page-table pool (bump allocated; PML4 root = 0x2000).
- 0x000F_0000: stack top (unused by payloads).
- Guest page tables identity-map VA 0..1 GiB with 2 MiB pages.
- Anything outside 0..1 MiB (e.g. 0x1000_0000) is a nested page fault, info2 = faulting GPA.
dom0 layout (`--features dom0`; 8192 contiguous host frames, GPA 0..0x0200_0000 = 32 MiB; was 512 frames / 2 MiB before card 12.0):
- 0x0001_0000: ELF load base (dom0-rt segments).
- 0x01FF_0000: stack top (dom0-rt `main.rs`).
- 0x0180_0000..: hypercall request / image staging buffers (SysInfo 0x0180_0000, DomCreate 0x0180_1000, DomBuild 0x0180_1100, DomList 0x0180_2000, read buffer 0x0180_3000, GrantMap 0x0180_4000, LinuxLoadReq 0x0180_5000); above dom0's ELF `.rodata` (which embeds the guest images) and below the stack.
- 0x0200_0000 (`FOREIGN_GPA`): where dom0 maps foreign grant pages (just above its RAM; was 0x0020_0000).
- Guest page tables identity-map VA 0..1 GiB with 2 MiB pages.
Test-only hypercall 0x7f00 "report": prints "[hc] report 0x{rdi:x}" and returns; not part of hv-abi.
## Preemption (Batch 6)
- The host LAPIC timer (vector 0x20, periodic) runs while a guest executes. Guest VMCBs set INTR intercept and V_INTR_MASKING, so a physical timer interrupt causes VMEXIT code 0x60 (EXIT_INTR). The interrupt is not injected into the guest.
- The scheduler treats EXIT_INTR as a yield: the active domain stays Ready and the next runnable domain gets the CPU. A guest that never yields (e.g. `spin`) can no longer hang the system.
- `DomUnpause` runs the child for a bounded number of preemption slices (UNPAUSE_PREEMPT_BUDGET = 16). If the child halts or dies first, the call returns 0 with the domain finished. If the budget runs out, the call also returns 0, the child stays Ready/Paused, and the caller may `DomDestroy` it. Plain SchedYield exits do not consume the budget.
## Grants (Batch 7)
- GrantOffer(rdi=gpa, rsi=flags) -> grant_ref (nonzero, unique per boot). gpa must be 4 KiB aligned and inside the caller's RAM. GRANT_FLAG_WRITE = 1<<0 (grantee maps RW; otherwise R). Other flag bits -> Inval; unmapped gpa -> Fault; table full -> NoMem.
- GrantMap(rdi=GPA of a GrantMapReq) -> 0. local_gpa must be 4 KiB aligned and OUTSIDE the caller's RAM, and not already mapped (Exist). Unknown or revoked grant -> NoEnt; own grant or bad alignment/range -> Inval.
- GrantUnmap(rdi=local_gpa) -> 0. Only mappings made by GrantMap; otherwise NoEnt. Frees empty NPT tables that the map created.
- GrantRevoke(rdi=grant_ref) -> 0. Owner only (else NoEnt). New maps fail at once; returns Busy while the grant is still mapped (the revoked flag stays set).
- Teardown: DomDestroy first removes every mapping of the victim's grants from other domains' NPTs (TLB flushed) and every mapping the victim held, then frees the victim's frames. mem free-frame count returns to its initial value.
- Grant hypercalls are available to every domain (not privileged-only). Channel layout: see docs/CHAN.md.
## Events & virtual interrupts (Batch 8)
- EventBind(rdi=GPA of EventBindReq) -> port id (>= 1). The CALLER receives: binds the directed port peer_domid -> caller delivering `vector`. vector < 32 (CPU exception range) or peer == caller -> Inval; rebinding the same pair updates the vector and returns the same id. The peer id is not checked at bind time.
- EventSend(rdi=peer_domid) -> 0. Needs a binding caller -> peer (else NoEnt). Sets the peer's single pending vector (a later send overwrites an undelivered one) and wakes it if halted.
- VirqInject(rdi=target_domid, rsi=vector) -> 0. Privileged only (else Perm). vector < 32 or > 255 -> Inval; unknown target -> NoEnt.
- Delivery: before VMRUN the vector goes in through EVENTINJ if guest RFLAGS.IF=1 and no interrupt shadow; otherwise V_IRQ + the VINTR intercept are armed and the vector is injected after the guest's `sti` (VMEXIT_VINTR 0x64). Bindings of a destroyed domain are dropped.
- VMEXIT_HLT (0x78): guest IF=0 -> domain finished (legacy). IF=1 -> RIP advances past `hlt`; with a pending vector the guest keeps running, otherwise the domain is marked halted and the scheduler yields (it runs again after EventSend/VirqInject or normal rescheduling).
- CPUID is intercepted (VMEXIT_CPUID 0x72). Hypervisor leaves: 0x4000_0000 -> EAX=0x4000_0001, EBX=ECX=EDX="Hvos" (signature "HvosHvosHvos"); 0x4000_0001 -> EAX="HV#1" (0x3123_5648), EBX=ECX=EDX=0; 0x4000_0002..=0x4FFF_FFFF -> zeros. Leaf 1 sets ECX[31] (hypervisor) and clears ECX[5] (VMX); leaf 0x8000_0001 clears ECX[2] (SVM). Guest rdmsr is limited to 0x10, EFER, FS/GS/KERNEL_GS base; other MSR handling was extended in Batch 11 (see below). Details: docs/VIRQ.md.
## Virtual PCI & VirtIO devices (Batch 9)
Full register-level detail: docs/VIRTIO.md. All state is per domain and emulated in the hypervisor via IOIO intercepts (no string/REP forms).
- PCI config mechanism #1: `0x0CF8` CONFIG_ADDRESS (bit31 enable, bus 23:16, dev 15:11, func 10:8, reg 7:2), `0x0CFC..=0x0CFF` CONFIG_DATA. Absent targets read all-ones. Bus 0 only, function 0 only.
- 00:00.0 host bridge 8086:1237. 00:01.0 virtio-console 1AF4:1003, BAR0 0xC000 (I/O, 64 B), IRQ 0x41. 00:02.0 virtio-blk 1AF4:1001, BAR0 0xC040 (I/O, 64 B), IRQ 0x42.
- BAR relocation is not honored; ports 0xC000..=0xC07F are fixed. Legacy virtio registers (offsets from BAR0): 0x00 features (0), 0x04 guest features, 0x08 queue PFN, 0x0C queue size (64), 0x0E queue select, 0x10 queue notify, 0x12 status (0 = reset), 0x13 ISR (read clears), 0x14+ device config (blk: u64 capacity = 128 sectors).
- virtio-console: queue 1 (TX) is logged as `[virtio-console] (d<id>) <text>`; queue 0 (RX) unused. virtio-blk: queue 0, 64 KiB ramdisk, 512-byte sectors, types IN=0/OUT=1, status OK=0/IOERR=1/UNSUPP=2.
- Completion raises the device vector through the domain's single pending virq (Batch 8 delivery rules).
- dom0> `pci-ls` and `virtio-test` exercise both devices (virtio-test result page: grant of GPA 0x80000).
## Linux guests & 16550A UART (Batch 10)
Full detail: docs/LINUX_GUEST.md.
- `Hc::DomLoadLinux = 30`: rdi = GPA of `LinuxLoadReq` (72 B, see Structs), rsi = 0; returns 0. Dom0-only. Target must be Ready and not Running (else Busy); on success it is Paused/built, so `DomUnpause` runs it. Limits: bzImage 1..=8 MiB, initrd <= 4 MiB, cmdline <= 1024 B, disk <= 4 MiB (else Inval). `disk_len != 0` backs the guest's virtio-blk with a read-only copy of that image (see docs/LINUX_IRQ_VIRTIO.md).
- 16550A UART: per-domain COM1 emulation on ports `0x3F8..=0x3FF`, output as `[linux-ttyS0] (d<id>) <line>`. Legacy ISA stubs (reads 0, writes ignored): `0x20-0x21`, `0xA0-0xA1`, `0x40-0x43`, `0x61`, `0x80`.
- Linux 64-bit entry (`startup_64`): long mode, `RIP = kernel_gpa + 0x200` (`kernel_gpa` = 0x10_0000 by default, or a non-relocatable image's non-zero `pref_address`), `RSI = 0x7000` (`BootParams`, 4096 B), `RSP = 0x6FF0`, `CR3 = 0x2000`, flat GDT at 0x1000 (CS 0x10, DS/ES/SS 0x18). Guest RAM 64 MiB (`LINUX_GUEST_RAM_BYTES`, grown by `DomLoadLinux` from the 1 MiB `DomCreate` allocation); identity map 0..64 MiB via 32 x 2 MiB pages (PML4 0x2000, PDPT 0x3000, PD 0x4000); cmdline 0x8000; ACPI tables 0xE_0000 (`acpi_rsdp_addr`); kernel 0x10_0000 or `pref_address`; initrd 0x80_0000 or `max(0x80_0000, align_up_2MiB(pref_address + init_size))`; E820: RAM 0..0x9FC00, ACPI reclaimable 0xE_0000..0xF_0000, RAM 0x10_0000..64 MiB (3 entries).
## Virtual LAPIC, guest MSRs & COM1 RX (Batch 11)
Full detail: docs/VLAPIC_MSR.md, docs/LINUX_GUEST.md.
- `Hc::DomConsoleInput = 32`: rdi = dom_id, rsi = byte (low 8 bits used) -> 0. Dom0-only (others get `Perm`). Pushes the byte into the target's 32-byte COM1 RX FIFO (`Inval` when the FIFO is full, `NoEnt` for an unknown dom_id). If the guest set IER bit 0, the target gets pending vIRQ 0x24 and is woken if halted.
- `Vlapic` MMIO: GPA `0xFEE0_0000..=0xFEE0_0FFF` (outside guest RAM, so every access is an #NPF handled by the hypervisor). Registers: 0x020 ID, 0x030 VERSION (0x0005_0014), 0x080 TPR, 0x0B0 EOI, 0x0F0 SVR (reset 0xFF; bit 8 = enable), 0x320 LVT timer (reset masked), 0x380 ICR, 0x390 CCR, 0x3E0 DCR, ISR 0x100..=0x170, IRR 0x200..=0x270 (read-only). Only 32-bit `mov` load/store/store-imm32 are decoded; any other access falls through to the fatal `[npf]` path. The timer counts hypervisor events (one count per host timer INTR exit or guest HLT), not bus clocks; DCR is stored but not applied.
- `GuestMsrs` (per domain; unlisted MSRs read 0 and ignore writes, no #GP):

| MSR | Name | Reset value | Notes |
|---|---|---|---|
| 0x0000_001B | IA32_APIC_BASE | 0xFEE0_0900 | storage only |
| 0x0000_00FE | IA32_MTRRCAP | 0 | read-only |
| 0x0000_01A0 | IA32_MISC_ENABLE | 0x1 | |
| 0x0000_0277 | IA32_PAT | 0x0007_0406_0007_0406 | |
| 0x0000_02FF | IA32_MTRR_DEF_TYPE | 0x0000_0C06 | |
| 0xC000_0081..=0xC000_0084 | STAR, LSTAR, CSTAR, SFMASK | 0 | mirrored to the VMCB save area |
| 0xC000_0100..=0xC000_0102 | FS_BASE, GS_BASE, KERNEL_GS_BASE | 0 | mirrored to the VMCB save area |
| 0xC000_0103 | IA32_TSC_AUX | 0 | |

  Unchanged: rdmsr 0x10 (TSC) and EFER (0xC000_0080) return live values; wrmsr to either injects #GP(0).
## hvgui protocol
## Real Linux guests, ACPI, IOAPIC & timers (Batch 12)
Full detail: docs/LINUX_GUEST.md (build, flags, `vm-linux-real`), docs/ACPI_IRQ.md (tables, ports, timing).
- xtask: `cargo xtask iso --dom0-shell [--linux-image <bzImage>] [--initramfs <cpio>] [--force-synthetic]` stages `target/linux-guest/{bzImage,initramfs.cpio}` (custom files copied; synthetic ones regenerated only when missing or `--force-synthetic`). `cargo xtask build-linux-guest [--force]` builds `bzImage-real` + `initramfs-real.cpio` (upstream Linux + BusyBox) for dom0's `vm-linux-real`.
- Memory: dom0 32 MiB (`FOREIGN_GPA` 0x0200_0000, staging at 0x0180_0000..); Linux guests 64 MiB (up to 256 MiB since card 24.0, see below); non-zero `pref_address` honoured for non-relocatable kernels (zero keeps the 0x10_0000 default).
- Guest ACPI (RSDP/XSDT/FADT/MADT at 0xE_0000), IOAPIC MMIO `0xFEC0_0000` (IOREGSEL +0x00, IOWIN +0x10, 24 pins), 8259 PIC (`0x20-0x21`, `0xA0-0xA1`), PIT ch0/ch2 + Port B (`0x40-0x43`, `0x61`), ACPI PM timer `0x608`.
- CPUID: leaf `0x4000_0010` returns `EAX = TSC_KHZ = 2_500_000`, `EBX = APIC_BUS_KHZ = 1_000_000`; leaf 1 masks TSC-deadline (ECX bit 24). PIT ch0, the vLAPIC timer and the PM timer are TSC-timed from `TSC_KHZ`.
- 16550A UART: LSR always THRE|TEMT; IIR reports RX (0x04) / TX-empty (0x02, cleared by reading IIR); the interrupt is level-triggered, re-raised as vector `0x24` (or the IOAPIC GSI 4 vector when unmasked) until serviced.
## Batch 13: LinuxLoadReq disk fields, calibrated TSC, real-guest devices
Full detail: docs/LINUX_GUEST.md section 7, docs/ACPI_IRQ.md, docs/VIRTIO.md, docs/LINUX_IRQ_VIRTIO.md.
- `LinuxLoadReq` (`#[repr(C)]`, `Hc::DomLoadLinux = 30`, `rdi` = its GPA) is 72 bytes since card 13.3 (was 56): `dom_id 0:u32`, `disk_cap_mib 4:u32` (was `_pad`; card 19.0), `bzimage_gpa 8:u64`, `bzimage_len 16:u64`, `initrd_gpa 24:u64`, `initrd_len 32:u64`, `cmdline_gpa 40:u64`, `cmdline_len 48:u64`, `disk_gpa 56:u64`, `disk_len 64:u64`. `disk_len == 0` means no disk (the virtio-blk keeps its 64 KiB ramdisk); otherwise `disk_len` <= 4 MiB (`MAX_LINUX_DISK`, else `Inval`) and the image is copied out of the caller's RAM (`Fault` if unmapped) into hypervisor-owned frames, read-only behind virtio-blk. Callers that zero the struct get the old behaviour. `disk_cap_mib` (card 19.0): `0` = the virtio-blk capacity is `disk_len`; otherwise the disk is `disk_cap_mib` MiB (at most 32, `Inval` if smaller than `disk_len`): `disk_len` bytes are copied to its start and the rest reads as zeroes, so a mostly-empty image is embedded trimmed. The disk is copied from the caller's RAM straight into its frames, never through the 8 MiB kernel heap. There is no ABI version bump: the struct is only read by `DomLoadLinux`, and the `hv-abi` unit test pins the size.
- `Hc::DomCreate` `mem_pages` is capped at `MAX_MEM_PAGES` = 16384 (was 2048) so a Linux guest can have its full 64 MiB as one extent (virtio needs that).
- CPUID `0x4000_0010` `EAX` is the calibrated host TSC kHz (fallback 2_500_000), not a constant; `EBX` stays 1_000_000. Hypervisor prints `HVOS_TSC_CAL_OK khz=<n> source=<pit|cpuid|fallback>` at boot.
- Guest XSAVE: guests may enable XCR0 x87|SSE|AVX; `XSETBV` is intercepted and validated (`#UD` without CR4.OSXSAVE, `#GP` on a bad index/value); AVX-512/PKU/XSAVES are hidden. OSXSAVE starts cleared in new guests.
- Linux guest devices added in Batch 13: DSDT with `PCI0` and a static `_PRT`, MADT overrides for GSI 10/11, virtio-blk (GSI 10) and virtio-console (GSI 11) interrupts routed through the IOAPIC.

## Batch 14: `vm-app` / `hvos.app=` guest contract and vsock echo
Details: docs/MICROVM_APP.md, docs/VIRTIO.md, docs/LINUX_GUEST.md. No hypercall or struct changes (`LinuxLoadReq` stays 72 bytes).
- Guest cmdline contract: `vm-app` loads the real Linux guest with `console=ttyS0,115200 earlyprintk=serial,ttyS0,115200 rdinit=/init no_timer_check hvos.app=/app/run` and the app ext2 image as `disk_gpa`/`disk_len` (<= 4 MiB). The guest `/init` mounts `/dev/vda`, executes `/mnt<hvos.app value>`, syncs, unmounts and powers off with `poweroff -f`. The payload reports success on ttyS0 (`HVOS_APP_OK` for `app-hello.img`). Without `hvos.app=` the normal `vm-linux-real` boot runs.
- vsock convention: guest CID 3, hypervisor echo service CID 2, port 1234. Any stream payload (<= 4096 bytes per packet) sent to CID 2:1234 is returned unchanged. Device: `00:03.0` `1af4:1012`, BAR0 `0xC081`, GSI 12.
- virtio-blk is writable (`T_OUT`, `T_FLUSH`) for Linux guests; guest RAM may span several extents.

## Batch 15: modern virtio devices and limits
No hypercall numbers or struct layouts change (`LinuxLoadReq` stays 72 bytes). Details: docs/VIRTIO.md section 7, docs/GRAPHICS.md.
- `MAX_LINUX_INITRD` raised to 8 MiB (card 15.2); a larger `initrd_len` still returns `Inval`. Other caps unchanged (`bzimage_len` <= 8 MiB, `cmdline_len` <= 1024, `disk_len` <= 4 MiB, `MAX_MEM_PAGES` 16384).
- Guest-visible hardware added in every domain: virtio-gpu `00:04.0` `1af4:1050` (GSI 13, vector `0x44` for synthetic domains) and virtio-input `00:05.0` `1af4:1052` (GSI 14, vector `0x45`), each with a 16 KiB 64-bit BAR4 MMIO window outside guest RAM. Accesses cause `#NPF` exits that the hypervisor decodes (1/2/4-byte `mov`/`movzx`) and emulates; they are not hypercalls.
- Host framebuffer: the hypervisor requests a Limine framebuffer and blits virtio-gpu `RESOURCE_FLUSH` rectangles into it (`crates/kernel/src/fb.rs`); there is no other guest-visible ABI.
- New frozen markers (guest userland): `HVOS_GPU_PROBE_OK`, `HVOS_GPU_SCANOUT_OK`, `HVOS_INPUT_OK`, `HVOS_GFX_DEMO_OK`. New hypervisor log line: `[virtio-gpu] scanout flush: flushes=<n> px=<n> nonzero=<n> checksum=0x<hex>`.
- `Hc::DomSetViewport = 33` (card 16.0): rdi = dom_id, rsi = GPA of `ViewportReq` (24 B: x,y,w,h,border_argb,flags; flags bit0 = visible). Dom0-only. w/h must be 1..=4096, x/y <= 4096 else `Inval`; unknown dom -> `NoEnt`. Default viewport is 0,0,1280,800 (unscaled blit); smaller is nearest-neighbour scaled with a 4 px border outside the rect.
  Card 16.1: `flags` bit1 (`VIEWPORT_QUERY`) = read-back only: the viewport is left unchanged and the call returns the target's count of non-zero pixels flushed to the host fb.
- `Hc::DomSetFocus = 34` (card 16.2): rdi = dom_id, rsi = op. Dom0-only. op 0 `FOCUS_SET` makes dom_id the focused domain (`FOCUS_NONE` = u32::MAX clears; unknown id -> `NoEnt`); op 1 `FOCUS_INJECT` (rdi ignored) delivers the 4-event synthetic key sequence to the focused domain's virtio-input only and returns events delivered (`NoEnt` when nothing is focused); op 2 `FOCUS_QUERY` returns events delivered so far to dom_id; other ops -> `Inval`. While a domain is focused, every other domain's virtio-input is also gated off (no EV_LED-triggered sequence). Destroying the focused domain clears the focus.

Batch 16 summary (cards 16.0-16.3, details above): `Hc::DomSetViewport = 33` (`ViewportReq` 24 B; flags bit0 visible, bit1 `VIEWPORT_QUERY` read-back) and `Hc::DomSetFocus = 34` (ops `FOCUS_SET`/`FOCUS_INJECT`/`FOCUS_QUERY`). Both are dom0-only. No other numbers are used or reserved. Dom0 commands using them: `win-layout`, `win-focus`, `vm-gfx-dual`, `vm-focus-test`, `vm-app-gui` (docs/COMPOSITOR.md).

## Batch 17 (card 17.0): `Hc::DomSendInput = 35`
- rdi = normalized x, rsi = normalized y (`0..=32767`, else `Inval`), rdx = op: `INPUT_PTR_MOVE` 0 (`ABS_X`, `ABS_Y`, `SYN_REPORT`), `INPUT_PTR_PRESS` 1 / `INPUT_PTR_RELEASE` 2 (`ABS_X`, `ABS_Y`, `BTN_LEFT` 1 / 0, `SYN_REPORT`). Dom0-only. Events go to the focused domain's virtio-input eventq only; returns the events delivered (3 or 4), `NoEnt` when no domain is focused, `Inval` for an unknown op. `vm-ptr-test` uses it (docs/VIRTIO.md).
- Batch 17 key ops (card 17.1): `INPUT_KEY_PRESS` 3 / `INPUT_KEY_RELEASE` 4: rdi = Linux `KEY_*` code, rsi ignored; sends `EV_KEY` 1/0 + `SYN_REPORT` (2 events) to the focused domain. Pointer ops keep rdi/rsi = normalized x/y.
- Post-43.0 input fix: `DomSendInput` ops `INPUT_PTR_REL` 5 (`rdi = dx`, `rsi = dy` two's-complement i32 -> `EV_REL REL_X`/`REL_Y` + `SYN_REPORT`), `INPUT_PTR_BTN_PRESS` 6 / `INPUT_PTR_BTN_RELEASE` 7 (`rdi = BTN_LEFT/RIGHT/MIDDLE` -> `EV_KEY` 1/0 + `SYN_REPORT`) target the focused domain's dedicated relative pointer `virtio-input` function at `00:0B.0` (`1af4:1052`, subsys `0x1101`, BAR4 `0xFE01_0004`, shared GSI 14, method-1 vector not used). The keyboard `00:05.0` device keeps `EV_ABS`/`BTN_LEFT` and the original ops 0..4. `FOCUS_QUERY` now returns the sum of keyboard + pointer events delivered to `dom_id`. `00:0B.0` advertises `EV_KEY` (`BTN_LEFT/RIGHT/MIDDLE`) + `EV_REL` (`REL_X/REL_Y/REL_WHEEL`) so Linux registers a second evdev node (`/dev/input/event1`) that Xorg binds as `hvOSPointer`. Both virtio-input devices resolve their interrupt through the IOAPIC redirection table (`Domain::raise_gsi`), and `hlt_wait_for_timer` wakes on `pending_virq`, `virq_backlog`, vLAPIC IRR or UART RX IRQs.
- Batch 17 `Hc::DomSetFocus = 34` extra ops (dom0-only): `FOCUS_POLL_HID = 3` pops one host i8042 byte (`byte | 1<<8` for mouse/aux, `NoEnt` when empty; port init on first poll); `FOCUS_DRAW_BAR = 4` draws the status bar in rows 0..36 (rdi = left pane dom id, rdx = right pane dom id or `FOCUS_NONE`; returns non-zero pixels written, `NoEnt` without a host framebuffer); `FOCUS_FB_SUM = 5` returns a 32-bit checksum of host framebuffer rows `rdi..height`. No new hypercall numbers beyond 35.

## Batch 23: `Hc::DomSetFocus = 34` op `FOCUS_FB_INFO = 7`
- dom0-only. Returns `(width << 32) | height` of the host framebuffer; `NoEnt` without one.

## Batch 18: `Hc::DomSetFocus = 34` op `FOCUS_DRAW_CURSOR = 6`
- dom0-only. rdi = `(cy << 16) | cx` (u16 each), rdx = 1 show/move, 0 hide; returns 0, `NoEnt` without a host framebuffer. Draws/moves the 12x19 `CursorOverlay`; `fb::with_host_fb` restores and re-composites it around every other host-fb access (flush, bar), so no guest or bar draw corrupts it. `FOCUS_FB_SUM` includes the sprite while shown.
- virtio-input `EV_KEY` now advertises `KEY_*` `1..=127` + `BTN_LEFT`/`BTN_RIGHT`; `DomSendInput` key ops 3/4 therefore reach guest Linux for any of those codes. No new hypercall numbers (still 35 max); `Ctrl+Alt+Q` is a dom0-side hotkey, not an ABI element.

## Batch 20 (card 20.0): `Hc::DomNetIo = 36`
- Modern PCI `virtio-net` `00:06.0` (`1af4:1041`, class `0x020000`, BAR4 `0xFE00_8004`, GSI 15, vector `0x46` for synthetic domains) in every domain; features `VERSION_1 | MAC | STATUS`, queues `rxq = 0` / `txq = 1`, MAC `52:54:00:12:34:<dom_id>`. The 12-byte `virtio_net_hdr_v1` is stripped on TX and prepended (zeroed, `num_buffers = 1`) on RX. Device details: crates/virtio-modern/src/net.rs.
- `DomNetIo` (dom0-only): rdi = dom_id, rsi = op, rdx = GPA in dom0 RAM, r10 = frame length (`NET_RX_PUSH`). `NET_TX_POP = 1` copies the oldest guest-transmitted Ethernet frame (<= `NET_FRAME_MAX` 1518 bytes; buffer must hold that much) to rdx and returns its length (`NoEnt` if none). `NET_RX_PUSH = 2` queues the frame (14..=1518 bytes) for the guest and raises its virtio-net IRQ via `Domain::raise_virq` (`Inval` bad length, `Busy` ring of 16 frames full, `Fault` bad buffer). `NET_STATS = 3` writes `NetStats` (64 B: tx_frames/rx_frames/tx_bytes/rx_bytes u64, rx_dropped/tx_dropped/tx_queued/rx_queued/status u32, mac [u8;6], pad [u8;6]) to rdx. Other ops: `Inval`; unknown domain: `NoEnt`.
- dom0 `vm-net-probe` prints `HVOS_NET_PROBE_OK`.

## Batch 20 summary (cards 20.0-20.3)
- Only one hypercall was added: `Hc::DomNetIo = 36` (above); the highest number is now 36. All Batch 20 networking above it is dom0-side.
- Gateway constants (`crates/virtio-modern/src/net_gw.rs`): `GW_IP` 10.0.2.2, `DNS_IP` 10.0.2.3, netmask /24, `GW_MAC = 52:54:00:12:35:02` (not `...:34:02`, which collides with the first guest, d2), lease `10.0.2.<14 + slot>`, TCP port 8080 answering `HTTP/1.0 200 OK` / `HVOS_GW_HTTP_OK`.
- `NetSwitch`: 4 ports, 8-entry MAC table; port `n` leases `10.0.2.<15 + n>` (`domA` 10.0.2.15, `domB` 10.0.2.16). No guest-visible ABI beyond virtio-net itself.
- dom0 commands: `vm-net-probe`, `vm-net-ping`, `vm-net-http`, `vm-net-desktop [--self-test]` (interactive mode is smoke-tested only). See docs/NET.md.

## Batch 21 summary (cards 21.0-21.3)
- Batch 21 adds one hypercall, `Hc::HostNetIo = 37` (dom0-only; `NoSys` if no `1af4:1000` uplink NIC was found): rdi = op (`HOST_NET_INFO` 0 writes the 6-byte MAC to the buffer and returns 6, `HOST_NET_TX` 1 sends rdx bytes from the buffer, `HOST_NET_RX` 2 receives one frame), rsi = dom0 buffer GPA, rdx = TX length. The highest hypercall number is now 37. No guest-visible ABI change. See docs/UPLINK.md.

## Batch 22 (22.0-22.2)
- `Hc::DomSetDisk = 39` (dom0-only): rdi = dom_id (not the caller), rsi = op, rdx = arg. `DISK_SET_WRITABLE` (0; rdx 1 = writable, the default; 0 = read-only, offers `VIRTIO_BLK_F_RO` and refuses OUT/FLUSH), `DISK_DIRTY_COUNT` (1; returns dirty 512-byte sectors), `DISK_DIRTY_BITMAP` (2; copies `DISK_DIRTY_BITMAP_BYTES` bytes (16384 since card 24.0; 8192 before) to dom0 GPA rdx, returns the count), `DISK_CLEAR_DIRTY` (3; returns the cleared count). Unknown op/arg `Inval`, unknown domain `NoEnt`, unmapped buffer `Fault`. 38 is reserved for `HostBlkIo`.
- 22.1: `DomSetDisk` ops `DISK_PERSIST` (4; rdx = slot 0..3: move the target's disk frames into the slot; `Exist` if taken, `Inval` if the target has no owned disk), `DISK_ATTACH` (5; serve the target's virtio-blk from the slot, clears dirty; `NoEnt` empty, `Busy` while the previous owner lives), `DISK_RELEASE` (6; free the slot's frames; `NoEnt` empty, `Busy` while the owner lives; rdi ignored but must differ from the caller).
- 22.2: `Hc::HostBlkIo = 38` (dom0-only; `NoSys` if no host `1af4:1001` virtio-blk disk): rdi = op, rsi = dom0 buffer GPA, rdx = first sector, r10 = sector count (1..=8, else `Inval`; range past the disk `Inval`). `HOST_BLK_INFO` (0) writes the capacity (u64 LE, 512-byte sectors) and returns it; `HOST_BLK_READ` (1) / `HOST_BLK_WRITE` (2) return the count; `HOST_BLK_FLUSH` (3) returns 0. Device error `Fault`, timeout `Busy`. `DomSetDisk` op `DISK_READ_SECTOR` (7; rdi = dom_id, rdx = dom0 GPA, r10 = sector) copies one 512-byte sector of the target's disk and returns 512 (`Inval` for no owned disk or a sector past the end). The highest hypercall number is still 39.
- `DomSetDisk` summary (Batch 22): ops 0..=7 = `DISK_SET_WRITABLE`, `DISK_DIRTY_COUNT`, `DISK_DIRTY_BITMAP`, `DISK_CLEAR_DIRTY`, `DISK_PERSIST`, `DISK_ATTACH`, `DISK_RELEASE`, `DISK_READ_SECTOR`; there are 4 kernel-side persistent slots (`DISK_SLOTS`). dom0 wraps ops 4-6 in the RAII `PersistDisk`. See docs/STORAGE.md.

## Batch 23 (card 23.0): `Hc::DomGpuMode = 40`
- `Hc::DomGpuMode = 40` (dom0-only): rdi = dom_id, rsi = width, rdx = height. Sets the scanout size the target's virtio-gpu advertises in `GET_DISPLAY_INFO` (default 1280x800); call it before `DomLoadLinux`/boot. Width must be 320..=1920 and height 240..=1200, both multiples of 4, else `Inval`; unknown domain `NoEnt`. The setting survives a device reset. `vm-scanout-resize-test` uses 600x700 with the `(20, 48, 600, 700)` viewport (1:1). The highest hypercall number is now 40. Batch 23 also adds `DomSetFocus` op `FOCUS_FB_INFO = 7` (no new number).

## Batch 24 (card 24.0): Alpine guest limits
- dom0-rt staging GPAs moved from `0x0100_xxxx` to `0x0180_xxxx` (SysInfo `0x0180_0000` ... dirty bitmap `0x0180_9000`..`0x0180_D000`, sector buffers `0x0180_D000` / `0x0180_E000`): the 9.6 MiB `alpine-rootfs.head` pushes dom0's `.rodata` past `0x0100_0000`.
- `DISK_DIRTY_BITMAP_BYTES` = 16384 (131072 sectors = 64 MiB, the largest disk). `DomCreate.mem_pages` up to 65536 (256 MiB); `LinuxLoadReq.disk_len` up to 12 MiB and `disk_cap_mib` up to 64. `DomLoadLinux` keeps the domain's whole contiguous RAM (at least 64 MiB): identity page tables and the e820 map cover it (max 1 GiB).
- The kernel asks Limine for a 256 KiB boot stack (`StackSizeRequest`): the larger `Domain` (dirty bitset) overflowed the default 64 KiB in the Phase 3 stages.

## Batch 26 (cards 26.0–26.3): SMP Multi-Core & Bare-Metal NVMe
- `Hc::SmpInfo = 41` (dom0-only, card 26.0): rdi = dom0 buffer GPA (at least `SMP_MAX_CPUS * 4` = 128 bytes). Writes the active Local APIC IDs (`u32` each) of all online CPUs and returns the online CPU count (`SysInfo.nr_cpus` also reports `smp::online_cpus()`). Used by `smp-probe`.
- `Hc::DomSmpRun = 42` (dom0-only, cards 26.1 & 26.3): rdi = op, rsi = dom_id.
  - `SMP_RUN_SUBMIT = 0`: dequeues a built `Ready` domain from `TABLE` and submits it to run to completion on an idle AP (woken via `WAKEUP_VECTOR = 0x21`, or synchronously on BSP under `-smp 1`).
  - `SMP_RUN_POLL = 1`: returns `Err(Busy)` while the domain is queued or running, or `Ok(last_apic_id)` once complete.
  - `SMP_RUN_SUBMIT_SLICE = 2`: submits a `Ready` domain to run one `UNPAUSE_PREEMPT_BUDGET` slice on an idle AP, setting `DomState::Paused` on preemption.
- `Hc::DomSetDisk = 39` op `DISK_WRITE_SECTOR = 8` (dom0-only, card 26.3): rdi = dom_id, rdx = dom0 buffer GPA, r10 = sector. Copies 512 bytes from `dom0` RAM into sector `r10` of the target domain's frame-backed disk (used to restore persisted sectors from bare-metal NVMe). Returns 512.

## Batch 27 (card 27.0): `Hc::DomSetCaps = 43` & Security Audit Ring
- `DomCaps` bitflags: `CAP_NET_WAN = 1 << 0`, `CAP_NET_PEER = 1 << 1`, `CAP_CLIPBOARD_OUT = 1 << 2`, `CAP_CLIPBOARD_IN = 1 << 3`, `CAP_FILE_XFER = 1 << 4`, `CAP_GRANT_OFFER = 1 << 5`, `CAP_ALL = 0x3F`. New domains default to `CAP_ALL`.
- `Hc::DomSetCaps = 43` (dom0-only): `rdi = op`, `rsi = dom_id`, `rdx = arg`:
  - `CAPS_SET = 0`: sets `dom_id`'s capability mask to `rdx & CAP_ALL`, returns new mask.
  - `CAPS_GET = 1`: returns `dom_id`'s capability mask.
  - `CAPS_AUDIT_READ = 2`: copies up to `SEC_AUDIT_MAX` (64) `SecAuditEntry` (32 B: `seq`, `tsc`, `dom_id`, `op_code`, `missing_cap`) records to `dom0` GPA `rdx`, returns entry count.
  - `CAPS_AUDIT_CLEAR = 3`: clears the audit ring buffer.
- `Hc::GrantOffer` checks `CAP_GRANT_OFFER`, returning `-EPERM` and logging to `SEC_AUDIT` when cleared. `NetSwitch` enforces `PORT_CAP_NET_WAN` / `PORT_CAP_NET_PEER` per port.
- `Hc::DomClipboard = 44` (dom0-only, card 27.1): `rdi = op`, `rsi = dom_id`, `rdx = dom0_buf_gpa` (or len for `CLIP_BAR_SET`), `r10 = len` (<= `CLIPBOARD_MAX = 4096`):
  - `CLIP_PULL = 0`: checks `CAP_CLIPBOARD_OUT` on `dom_id` (denies with `-EPERM` + audit log if cleared); copies guest's `virtio-vsock` port `1235` `clip_out` buffer to `dom0` GPA `rdx` and returns byte count.
  - `CLIP_PUSH = 1`: checks `CAP_CLIPBOARD_IN` on `dom_id` (denies with `-EPERM` + audit log if cleared); copies `r10` bytes from `dom0` GPA `rdx` into guest's `clip_in` buffer and returns byte count.
  - `CLIP_BAR_SET = 2`: sets/clears the status-bar `[CLIP: dom<id> <len>B]` indicator rendered by `FOCUS_DRAW_BAR`.
- `Hc::DomFileXfer = 45` (dom0-only, card 27.2): `rdi = op`, `rsi = dom_id`, `rdx = dom0_buf_gpa`, `r10 = len` (<= `FILE_XFER_MAX = 32768`):
  - `XFER_PULL = 0`: checks `CAP_FILE_XFER` on `dom_id`; copies guest's `virtio-vsock` port `1236` `xfer_out` buffer (`<path>\n<bytes>`) into `dom0` GPA `rdx`.
  - `XFER_PUSH = 1`: checks `CAP_FILE_XFER` on `dom_id`; copies `r10` bytes (`<dst_path>\n<bytes>`) into guest's `xfer_in` buffer.
  - `XFER_AUDIT_POLICY = 2`: records a `qrexec` policy denial for `dom_id` in `SEC_AUDIT`.

## Batch 29 (card 29.0): Delegated `CAP_NET_DRV` & `sys-net`
- `CAP_NET_DRV = 1 << 6` (`0x40`) added to `DomCaps` (excluded from default `CAP_ALL = 0x3F`; must be explicitly granted by `dom0` via `Hc::DomSetCaps(CAPS_SET, dom_id, mask)` where `mask` allows `CAP_ALL | CAP_NET_DRV`).
- `Hc::HostNetIo = 37` is now callable by any domain holding `CAP_NET_DRV` (as well as `dom0` for legacy gates). Unprivileged domains without `CAP_NET_DRV` receive `-EPERM` and emit a `SEC_AUDIT` entry (`op_code = 37`, `missing_cap = 0x40`).

## Batch 31 (card 31.0): Multi-vCPU Table & `Hc::DomSetVcpus = 46`
- `MAX_VCPUS_PER_DOM = 4`. `DomCreate.nr_vcpus` (`0` defaults to `1`; `> 4` returns `Inval`) and `Hc::DomSetVcpus = 46` (dom0-only) configure per-domain vCPUs, allocating a dedicated 4 KiB `VMCB` (and `SvmVcpu` support frames, tracked in `Domain::allocs` and freed by `DomDestroy`) per AP (`vcpu 1..N-1`) initialized in `VCPU_STATE_WAIT_SIPI` (`2`), while BSP (`vcpu 0`) starts in `VCPU_STATE_RUNNABLE` (`1`). `DomInfo.nr_vcpus` reports the configured count.
- `Hc::DomSetVcpus = 46` (`rdi = op`, `rsi = dom_id`, `rdx = arg1`, `r10 = arg2`):
  - `VCPU_OP_SET_COUNT = 0`: configures `dom_id` to `rdx` (`1..=4`) vCPUs on a non-running domain; returns configured count.
  - `VCPU_OP_QUERY = 1`: queries `vcpu_id = rdx` (`0..nr_vcpus`), optionally writes `VcpuInfo` (32 B: `vcpu_id`, `apic_id`, `state`, `nr_vcpus`, `vmcb_pa`, `rip`) to `dom0` GPA `r10`, and returns `VCPU_STATE_*` (`OFFLINE=0`, `RUNNABLE=1`, `WAIT_SIPI=2`, `HALTED=3`, `DEAD=4`).
  - `VCPU_OP_READ_MADT = 2`: copies the guest's ACPI MADT from GPA `0xE0200` (`ACPI_BASE_GPA + MADT_OFF`) into `dom0` GPA `rdx` (up to `r10` bytes) and returns the MADT byte length.
- `Hc::DomUnpause` (`rsi = vcpu_id`) and `Hc::DomSmpRun` (`rdx = vcpu_id`) validate `vcpu_id < nr_vcpus` (default `0` for BSP; returns `Busy` for `WAIT_SIPI` APs until SIPI bring-up in 31.1).
- Guest ACPI MADT (`linux_boot::acpi::build_tables_for_vcpus`) emits `N` enabled `Processor Local APIC` entries (`type = 0`, `len = 8`, `acpi_id = 0..N-1`, `apic_id = 0..N-1`, `flags = 1`). `dom0` staging page `0x0181_4000` holds `VcpuInfo` (`+0x000`) and MADT read-back (`+0x100`).
- Virtual LAPIC IPI & SMP (cards 31.1–31.3): xAPIC `ICR_LOW`/`ICR_HIGH` (`0x300`/`0x310`), `LDR`/`DFR` (`0x0D0`/`0x0E0`), and x2APIC `MSR 0x830` intercept `DELIVERY_INIT`, `DELIVERY_STARTUP` (waking `WAIT_SIPI -> RUNNABLE` at `(VV<<8):0`), and `DELIVERY_FIXED` (physical and flat-logical destinations, injecting via `VMCB.EVENTINJ`). `TrustZone::GuiWork` (`[GUI]`) defaults to `vcpus = 2` (`256 MiB` RAM).

## Batch 32 (card 32.0): Read-Only `/dev/vdb` `gui-rootfs.ext4` (`DISK_ATTACH_GUI_RO = 9`)
- `Hc::DomSetDisk = 39` op `DISK_ATTACH_GUI_RO = 9` (dom0-only): exposes PCI slot `00:07.0` (`1AF4:1001`, BAR0 `0xC0C1`, `BLK2_GSI = 11`) backed by `VirtioBlkRo` (`crates/kernel/src/virtio.rs`) and `host_blk::GUI_DISK` (`VIRTIO_BLK_F_RO`), returning the 512-byte sector count (`1048576` for `512 MiB` `gui-rootfs.ext4`) or `NoEnt` if no host `VIRTIO_BLK_F_RO` disk is attached. Guest `/init` mounts `/dev/vdb` read-only at `/mnt/gui` with zero guest RAM overhead.

## Batch 33 (card 33.0): VirtIO-Sound PCI Audio Device (`SND_ATTACH = 10`)
- `Hc::DomSetDisk = 39` (`DomDevCtrl`) op `SND_ATTACH = 10` (dom0-only): exposes PCI slot `00:08.0` (`1AF4:1019`, Subsystem `1AF4:0019` = `VIRTIO_ID_SOUND`, Class `0x040100`, transitional VirtIO 1.0 with BAR0 `0xC0E1` at `0xC0E0..=0xC0FF` and BAR4 `0xFE00_C004`, `SND_GSI = 12`, legacy vector `SND_IRQ = 0x48`) backed by `VirtioSnd` (`crates/kernel/src/virtio_snd.rs`), returning `0` on success.
- Device config reports `jacks = 1`, `streams = 1`, `chmaps = 1`, `controls = 0`. Virtqueues: `0 = control` (`JACK_INFO`, `PCM_INFO` for playback stream 0 at `44.1/48 kHz` `S16_LE` `1..=2` ch, `CHMAP_INFO` stereo `FL/FR`, and PCM lifecycle `SET_PARAMS`/`PREPARE`/`START`/`STOP`/`RELEASE`), `1 = event`, `2 = tx` (draining raw `S16_LE` PCM frames into a bounded 64 KiB per-domain ring buffer once `Running`), `3 = rx`. Exercised by `vm-snd-probe-test` (`HVOS_VIRTIO_SND_PROBE_OK`, `/dev/snd/pcmC0D0p`) and `vm-snd-pcm-test` (`HVOS_VIRTIO_SND_PCM_GUEST_OK`, `HVOS_VIRTIO_SND_PCM_OK`).
- `SND_STATS = 11` (card 33.1): `rdi = dom_id`, `rsi = 11`, `rdx = dom0 GPA` (optional) -> copies 40-byte `SndStats` (`total_tx_bytes`, `total_tx_frames`, `nonzero_samples`, `buffered_bytes`, `state`, `rate_hz`, `channels`) and returns `total_tx_frames`.
- `SND_DRAIN = 12` (card 33.1): `rdi = dom_id`, `rsi = 12`, `rdx = dom0 GPA`, `r10 = max_len` (<= `65536`) -> drains buffered `S16_LE` PCM bytes from the domain's 64 KiB ring buffer into `dom0` RAM and returns bytes copied.
- `SND_PUMP = 13` (card 33.2): `rdi = focused_dom_id` (or `FOCUS_NONE` for active kernel focus), `rsi = 13`, `rdx = dom0 GPA` (optional 48-byte `HostAudioStats`: `focused_bytes`, `focused_nonzero`, `muted_bg_bytes`, `muted_bg_samples`, `dma_submits`, `backend`, `focused_dom`), `r10 = flags` (bit 0 resets cumulative counters) -> drains all domains' `VirtioSnd` PCM ring buffers, routing only the focused domain to host AC97 DMA (`AUDIO_BACKEND_AC97 = 1`) and silently discarding unfocused domains. Exercised by `vm-snd-alsa-test` (`HVOS_VIRTIO_SND_ALSA_GUEST_OK`, `HVOS_VIRTIO_SND_ALSA_OK`).

## Batch 34 (cards 34.0–34.2): Cyber-Druid HUD, Dirty-Rect Blits, Fast-Path VMEXITs & Launcher
- `TabBarReq.hud_telemetry` (`u32`, previously `_pad`, keeping `TabBarReq` at 112 B, card 34.0): packed/unpacked via `pack_tab_hud(active_vcpus, free_ram_mib, audio_on)` / `unpack_tab_hud` (`bit 31 = TAB_HUD_VALID`, `bit 24 = TAB_HUD_AUDIO_ON`, `bits 23:16 = active_vcpus`, `bits 15:0 = free_ram_mib`). `FOCUS_DRAW_TABS = 8` renders the `32px` Cyber-Druid top bar (`#0B0F17`, `[+ TAB]`, right-aligned telemetry strip).
- `Hc::DomSetFocus = 34` op `FOCUS_BLIT_SURFACE = 9` (dom0-only, card 34.1): `rdi = dom_id`, `rdx = force_full` (`0` = dirty bounding box, `1` = full viewport) -> blits `dom_id`'s `Gpu2d` dirty rect (or full scanout after tab switch / `mark_full_dirty`) into the host framebuffer and returns blitted pixel count.
- `Hc::DomSetFocus = 34` op `FOCUS_PERF_STATS = 10` (dom0-only, card 34.1): `rdi = dom_id`, `rdx = dom0 GPA` -> writes `PerfStats` (48 bytes in card 34.1, 72 bytes since card 42.1 adds the pending damage box; see Batch 42) (`flushes`, `dirty_flushes`, `full_equiv_px`, `actual_blitted_px`, `fast_apic_exits`, `rdtsc_passthrough`) and returns `0`. `dom0` staging page `0x0181_5000` holds `PerfStats`.
- `FOCUS_SET` releases any held `Shift`/`Ctrl`/`Alt` modifiers on the previous and newly focused domains (`VirtioInput::release_modifiers`) and marks the newly focused domain for a full-viewport repaint.
- `Hc::DomSetFocus = 34` op `FOCUS_DRAW_LAUNCHER = 11` (dom0-only, card 34.2): `rdi = selected_row` (`0..=3` or `u64::MAX`) -> renders the centered Cyber-Druid `[+ TAB]` launcher modal overlay (`[1] Work`, `[2] Vault`, `[3] Gui`, `[4] Disp`, `[Esc] Cancel`) on the host framebuffer and returns non-zero pixels written.

## Batch 35 (card 35.0): Physical NVMe Safe-Probe Guard (`Hc::HostBlkIo = 38`)
- On bare-metal NVMe attach (`crates/kernel/src/nvme.rs`), LBA 0 is inspected for `HVOS_NVME_MAGIC = b"HVOSNVME"` (8 bytes at offset 0). If absent (except blank zeroed QEMU CI test disks with `serial=hvos*`), the namespace is mounted read-only (`safe_ro = true`) and `HOST_BLK_WRITE` returns `-EPERM` (`Errno::Perm`) while logging `HVOS_NVME_SAFEGUARD_BLOCKED`.
- New `Hc::HostBlkIo` ops (dom0-only):
  - `HOST_BLK_SAFEGUARD_STATUS = 4`: returns bitflags (`HOST_BLK_FLAG_IS_NVME = 1<<0`, `HOST_BLK_FLAG_SAFE_RO = 1<<1`, `HOST_BLK_FLAG_HAS_MAGIC = 1<<2`; `0` on non-NVMe `virtio-blk`).
  - `HOST_BLK_NVME_FORMAT = 5`: requires `rdx == HOST_BLK_FORMAT_CONFIRM_MAGIC` (`0x4856_4F53_4E56_4D45`, else `Perm`). Writes the 512-byte `HVOSNVME` header (magic, version `1`, sectors, FNV-1a checksum) to LBA 0, flushes, clears `safe_ro`, and returns `0`.
  - `HOST_BLK_NVME_SET_SAFE_RO = 6`: `rdx = 1` enables `safe_ro`; `rdx = 0` clears `safe_ro` only if `HVOSNVME` magic is present or `r10 == HOST_BLK_UNSAFE_OVERRIDE_MAGIC` (`0x554E_5341_4645_4E56`), else `Perm`.
- `Hc::DomSetFocus = 34` op `FOCUS_HW_INFO = 12` (dom0-only, card 35.1): copies 64-byte `HwInfo` (`rsdp_phys`, `mcfg_base`, `lapic_phys`, `ioapic_phys`, `hpet_phys`, `tsc_khz`, `rsdp_rev`, `invariant_tsc`, `pci_devices`, `lapic_count`, `ioapic_count`, `mcfg_count`, `bridge_vendor`, `bridge_device`, `tsc_source`) to `dom0` GPA `rdi` and returns `0`. `dom0` staging page `0x0181_6000` holds `HwInfo`.
- `Hc::DomSetFocus = 34` op `FOCUS_HW_REPORT = 13` (dom0-only, card 35.2): copies 128-byte `HwReport` (`cpu_flags` `HW_CPU_{SVM,NPT,NRIPS,INVARIANT_TSC,AVIC}`, `svm_asids`, `tsc_khz`, `tsc_source`, `nr_cpus`, `total_ram_mib`, `free_ram_mib`, `mcfg_base`, `pci_devices`, `bridge_vendor`/`device`, `nvme_*` BDF/VID:DID/sectors/safeguard flags, `nic_*` BDF/VID:DID/MAC/link/backend, `rsdp_phys`/`hpet_phys`/`ioapic_phys`) to `dom0` GPA `rdi` and returns `0`. Used by `hw-report`.

## Batch 36 (cards 36.0–36.2): `hv-trace` Flight Recorder, `virtio-snd` Backpressure & Torture Test

### Flight Recorder ABI (card 36.0)

**`TraceEvent` (24 bytes, `#[repr(C)]`, card 36.0):**
```
tsc: u64           // invariant TSC at record time
dom_id: u16        // domain that generated the event
vcpu_id: u8        // vCPU within the domain
cpu_id: u8         // physical host CPU that recorded the event
kind: u16          // event kind (TRACE_*)
flags: u16         // event-specific flags
arg0: u32          // first argument (meaning depends on kind)
arg1: u32          // second argument
```

**Trace event kinds (`TraceEvent.kind`):**
| Value | Constant | Description |
|-------|----------|-------------|
| 1 | `TRACE_VMEXIT` | VMEXIT exit code in `flags`, `info1` in `arg0`, `info2` in `arg1` |
| 2 | `TRACE_HYPERCALL` | Hypercall number in `flags`, arg0/arg1 in `arg0`/`arg1` |
| 3 | `TRACE_VIRTIO_SND_TX` | `arg0=bytes`, `arg1=frames` submitted to ring buffer |
| 4 | `TRACE_SND_PUMP` | `flags=focused_dom_id`, `arg0`/`arg1`=bytes submitted (hi/lo) |
| 5 | `TRACE_GPU_BLIT` | `flags=force_full` (0/1), `arg0=pixels_blitted` |
| 6 | `TRACE_IRQ_INJECT` | `flags=vector`, `arg0=target_vcpu` |
| 7 | `TRACE_FAULT` | `flags=vector`, `arg0=error_code`, `arg1=rip` |
| 8 | `TRACE_CLIPBOARD` | Card 37.0: `op` in `flags`, `src_dom_id` in `arg0`, `dst_dom_id \| (result << 16)` in `arg1` |
| 9 | `TRACE_DIODE` | Card 37.2: `op` in `flags`, `src_dom_id` in `arg0`, `dst_dom_id \| (result << 16)` in `arg1` (mirrors `TRACE_CLIPBOARD`) |
| 10 | `TRACE_SNAPSHOT` | Card 38.0: `SnapshotOp` in `flags`, target `dom_id` in `arg0`, encoded result in `arg1` |
| 11 | `TRACE_PKG` | Card 39.0: `PkgOp` in `flags`, owner `dom_id` in `arg0`, encoded result in `arg1` |
| 12 | `TRACE_TEMPLATE` | Card 41.0: `TemplateOp` in `flags`, target `dom_id` in `arg0`, encoded result in `arg1` |

**`Hc::DomSetFocus = 34` trace sub-ops (dom0-only, card 36.0):**
- `FOCUS_TRACE_DUMP = 14`: `rdi = count` (entries per CPU to dump; `0` = stats headers only). Dumps last `count` entries per active CPU to host serial console. Returns number of CPUs dumped.
- `FOCUS_TRACE_CLEAR = 15`: clears all per-CPU ring buffers (heads, counters). Returns 0.

**Dom0 command:** `hv-trace [dump|clear|stats]` — wraps the above sub-ops. `stats` uses `FOCUS_TRACE_DUMP` with count=0. All return `HVOS_TRACE_OK`.

### `virtio-snd` Backpressure (card 36.1)

- `VirtioSnd::service_tx` **always completes TX descriptors** with `VIRTIO_SND_S_OK`, even when the 64 KiB per-domain TX ring buffer is full.
- On full ring: **drop oldest samples** (advance `read_idx`), record a `TRACE_VIRTIO_SND_TX` event with dropped byte count, write new samples into freed space.
- Guest ALSA stream never blocks on hypervisor; worst case = inaudible sample drops, not XRUNs.
- Host AC97 BDL index advancement hardened so DMA never stalls under concurrent `SND_PUMP` + `virtio-gpu` blits + VMEXIT fast-paths.

### `fbDOOM` Sustained Stability (card 36.1)

- `VirtioSnd::handle_pcm_ctrl` permits `Idle -> Prepared` once `rate_hz != 0`, allowing `snd_pcm_prepare`/`resume` after `EPIPE`/`ESTRPIPE` without re-sending `SET_PARAMS`.
- `host_audio_pump` submits at most one BDL period per call, rate-limited by AC97 sample clock.
- Focus-gated pump: only focused domain reaches AC97 DMA; background tabs counted (`muted_bg_bytes`, `muted_bg_samples`) and discarded.

### `vm-torture-test` (card 36.2)

- Spawns 4 tabs (`[GUI]` 2vCPU/256MiB, `[VAULT]` 1vCPU/64MiB air-gapped, `[DISP]` 1vCPU/64MiB fbDOOM, `[WORK]` 1vCPU/64MiB CLI) all with `SND_ATTACH` + active `virtio-gpu` scanouts.
- 20 rapid focus cycles (`Ctrl+1..4` via `HidBridge` `TabSelect`), pumping `SND_PUMP` + injecting keyboard/pointer events each cycle.
- 5× close/reopen churn: `Ctrl+W` closes `[DISP]`/`[WORK]`, `tab-open` reopens them.
- `hv-trace stats` inspection: asserts **zero `TRACE_FAULT` (kind=7) entries**.
- Teardown verifies `mem: free=` before == after (`HVOS_TORTURE_STRESS_OK`).

## Batch 37 (card 37.0): Hypervisor Global Clipboard & Trust-Zone Policy Engine (`Hc::DomClipboardOp = 47`)

### Clipboard ABI (card 37.0)

**`Hc::DomClipboardOp = 47`** (dom0-only): `rdi = op` (`ClipboardOp`), `rsi = src/dst dom_id`, `rdx = buffer GPA` or flags, `r10 = len/flags`.

**Register encodings (per op):**
- `CLIPBOARD_COPY`: `rsi = src_dom_id`, `rdx = buffer GPA` (in the caller's RAM), `r10 = len` (<= 64 KiB). Copies `len` bytes into `src_dom_id`'s private staging slot.
- `CLIPBOARD_LATCH`: `rsi = src_dom_id`, `rdx = src_zone`, `r10 = flags`. Promotes the staged buffer into the global slot with `src_zone` metadata.
- `CLIPBOARD_PASTE`: `rsi = dst_dom_id`, `rdx = buffer GPA`, `r10 = len | (dst_zone << 40) | (override << 48)`. `len` is the max receive length (low 32 bits), `dst_zone` is the destination trust zone (bits 40..=47), and `override` is the `CLIPBOARD_ALLOW_DOWNGRADE_UPGRADE` flag (bit 48).
- `CLIPBOARD_WIPE`: all arguments ignored.
- `CLIPBOARD_STATS`: `rdx = buffer GPA` for a 48-byte `ClipboardStats`.

**`ClipboardOp` values:**
| Value | Constant | Description |
|-------|----------|-------------|
| 0 | `CLIPBOARD_COPY` | Stage payload into domain-private staging slot (max 64 KiB, zero-padded on clear). |
| 1 | `CLIPBOARD_LATCH` | dom0-only: promotes a source domain's staged buffer into the global clipboard slot with `src_dom_id` and `src_zone` metadata. |
| 2 | `CLIPBOARD_PASTE` | Copies the global clipboard into the target domain's receive buffer **only** if dom0 granted a single-use paste token for `(src_zone -> dst_zone)` and clears the global buffer immediately on consumption. |
| 3 | `CLIPBOARD_WIPE` | dom0-only: zeroes both the global clipboard slot and per-domain staging buffers. |
| 4 | `CLIPBOARD_STATS` | Returns byte length, `src_dom_id`, `src_zone`, latch count, paste count, and denied-attempt count. |

**Trust zones (for clipboard ACLs):**
| Value | Constant | Description |
|-------|----------|-------------|
| 0 | `TrustZone::Work` | Standard work zone. |
| 1 | `TrustZone::Vault` | High-security vault zone (air-gapped by default). |
| 2 | `TrustZone::Disposable` | Disposable/ephemeral zone (untrusted). |
| 3 | `TrustZone::Dev` | Development zone. |

**Policy rules:**
- Same-zone paste: always allowed.
- `WORK` <-> `VAULT` (upgrade/downgrade): allowed.
- `DEV` -> `VAULT`: allowed (treated as a backbone move).
- `DISPOSABLE` -> `VAULT`: requires the explicit `CLIPBOARD_ALLOW_DOWNGRADE_UPGRADE` override flag (bit 48), otherwise denied (`-EPERM`).
- Cross-zone reads without a latch (empty global clipboard): denied (`-ENOENT`).
- Second `PASTE` without re-latch: returns `-ENOENT` (global buffer auto-wiped on consumption).

**Trace event:**
- `TRACE_CLIPBOARD = 8`: records `(op, src_dom_id, dst_dom_id, result_code)` for every clipboard operation.

**Dom0 command:** `clipboard-policy-test` — verifies the above policy rules and zero frame leaks. Prints `HVOS_CLIPBOARD_POLICY_OK` on success.

## Batch 37 (card 37.1): Global Clipboard Hotkey Broker (`Ctrl+Shift+C/V/X`) & `dom0> clipboard`

### Hotkey broker (dom0-side, no new hypercall numbers)
The dom0 compositor `HidBridge` hotkey router drives the existing `Hc::DomClipboardOp` (47) state
machine from the PS/2 scancode stream (see `crates/virtio-modern/src/input.rs` `Hotkeys`):

- `Ctrl+Shift+C` → `KeyAction::ClipCopy`: latches the focused tab's staged clipboard into the
  hypervisor global slot. For a real guest it first pulls the guest's `clip_out` buffer
  (`Hc::DomClipboard` `CLIP_PULL`, vsock port 1235) into dom0 RAM and `CLIP_OP_COPY`s it into the
  domain's private staging slot; then `CLIP_OP_LATCH` promotes it with `src_zone = trust_zone.abi_zone()`.
  The status-bar badge updates to `[CLIP: <ZONE> <N>B]` (zone codes 0=`WORK`, 1=`VAULT`, 2=`DISP`,
  3=`DEV`). Payload bytes never reach an unfocused domain: they only transit dom0 RAM and the
  hypervisor staging buffers.
- `Ctrl+Shift+V` → `KeyAction::ClipPaste`: authorizes a single-use paste of the global clipboard
  into the focused tab via `CLIP_OP_PASTE` with `(max_len | (dst_zone << 40))` in `r10`. The
  hypervisor enforces the trust-zone ACL and auto-wipes the global buffer on consumption (a second
  paste without re-latch returns `-ENOENT`). dom0 types the sanitized text into the focused guest
  and clears the badge.
- `Ctrl+Shift+X` → `KeyAction::ClipWipe`: immediately zeroes the hypervisor global clipboard and
  every per-domain staging buffer (`CLIP_OP_WIPE`) and resets the badge.

### `dom0> clipboard status|wipe` (card 37.1)
- `clipboard status` — reads `CLIP_OP_STATS` (`ClipboardStats`, 48 B) and prints the latched state:
  `status`, `src_dom`, `zone`, `bytes`, `latches`, `pastes`, `denials`.
- `clipboard wipe` — issues `CLIP_OP_WIPE` (zeroes global + per-domain staging buffers, resets
  counters) and clears the badge.

### Guest helper `hvos-clip copy | paste` (card 37.1)
`/bin/hvos-clip` gains `copy`/`paste` subcommands as aliases of `put`/`get` over the existing
`virtio-vsock` clipboard channel (host CID 2, port 1235 → per-domain `clip_out`/`clip_in` staging
buffers). `hvos-clip copy <text>` stages text into `clip_out` (consumed by dom0's
`Ctrl+Shift+C` → `CLIP_OP_COPY`/`CLIP_OP_LATCH`); `hvos-clip paste` reads the bytes dom0 pushed via
`CLIP_OP_PASTE` + `CLIP_PUSH`.

### Dom0 command: `vm-clipboard-hotkey-test`
Drives the hotkey broker end-to-end with three 1 MiB flat domains (`[WORK]`, `[VAULT]`, `[DISP]`)
through a `TabManager` + `HidBridge` (`Ctrl+2` = `Set-1 0x03` for VAULT focus, `Ctrl+Shift+C`
= `0x1D 0x2A 0x2E`, `Ctrl+Shift+V` = `0x1D 0x2A 0x2F`, `Ctrl+Shift+X` = `0x1D 0x2A 0x2D`):
`[WORK]` stages a 25-byte sentinel, `Ctrl+Shift+C` latches it (Work zone), `[DISP]` cannot read it
(`-EPERM`, and the denial does not consume the buffer), focus switches to `[VAULT]`,
`Ctrl+Shift+V` delivers the exact sentinel and auto-wipes the global buffer, `Ctrl+Shift+X` zeroes
the counters, and teardown verifies zero leaked frames. Prints `HVOS_CLIPBOARD_HOTKEY_OK`.

## Batch 37 (card 37.2): Inter-VM File Diode (`Hc::DomFileDiodeOp = 48`)

### Diode ABI (card 37.2)

**`Hc::DomFileDiodeOp = 48`** (dom0-only): a `qvm-copy`-style one-way file transfer staged in the
hypervisor (`crates/kernel/src/diode.rs`) and mediated by `dom0` trust-zone policy. A single
bounded 256 KiB staging slot (`DIODE_STAGING_MAX`, spinlock, `no_std`) holds the payload bytes, a
sanitized filename, source/destination domain ids, source/destination trust zones, and the SHA-256
digest (`DIODE_SHA256_LEN = 32`) of the payload. A successful receive verifies the digest, copies
the payload to the caller's receive buffer, emits `TRACE_DIODE` (`kind = 9`), and immediately
zeroes (`write_volatile`/`write_bytes`) the staging buffer — single-use delivery.

**`FileDiodeOp` values (in `rdi`):**
| Value | Constant | Description |
|-------|----------|-------------|
| 0 | `DIODE_STAGE` | `rdx` = GPA of a `DiodeStageReq` (168 B) in `dom0` RAM; stages payload + filename + src/dst metadata, computes SHA-256. Returns byte length. |
| 1 | `DIODE_AUTHORIZE` | `rsi` = dst_dom_id, `rdx` = dst_zone, `r10` = flags. Records the explicit `dom0` authorization needed for `WORK -> VAULT` (and `DEV -> VAULT`) backbone moves. |
| 2 | `DIODE_RECEIVE` | `rsi` = dst_dom_id (must match the staged destination), `rdx` = receive buffer GPA (dom0 RAM), `r10` = flags. Verifies SHA-256, copies, single-use wipes. Returns byte length. |
| 3 | `DIODE_WIPE` | Unconditionally zeroes the staging buffer and resets counters. |
| 4 | `DIODE_STATS` | `rdx` = GPA for a 60-byte `DiodeStats` (byte_len, src/dst dom ids, src/dst zones, stage/receive/deny counts, SHA-256 digest). |

**`DiodeStageReq` (168 bytes, `#[repr(C)]`):** `src_dom_id: u32`, `src_zone: u8`, `dst_dom_id: u32`,
`dst_zone: u8`, `flags: u64` (`DIODE_ALLOW_DISPOSABLE_TO_VAULT = 1 << 0`), `payload_gpa: u64`,
`payload_len: u64`, `filename: [u8; 127]` (NUL-terminated).

**Directional trust-zone ACLs (enforced on receive):**
- Same-zone transfers are always allowed.
- `WORK -> VAULT` (and `DEV -> VAULT` backbone) require `DIODE_AUTHORIZE` (the `authorized` token).
- `DISPOSABLE -> VAULT` is denied with `-EPERM` unless `DIODE_ALLOW_DISPOSABLE_TO_VAULT`
  (`--force-override`) is supplied (via the stage request, the authorize flags, or the receive flags).
- An unprompted cross-domain read (destination id mismatch / empty slot) is denied (`-EPERM`/`-ENOENT`).

**Trace event:** `TRACE_DIODE = 9` records `(op, src_dom_id, dst_dom_id, result_code)` for every
diode operation (mirrors `TRACE_CLIPBOARD`).

**SHA-256:** `hv_abi::sha256(&[u8]) -> [u8; 32]` is a pure `no_std` FIPS 180-4 implementation
(streaming `Sha256` state + `sha256` convenience fn) shared by the kernel (`diode.rs`) and `dom0`
(`shell.rs`) so both compute identical digests end-to-end.

**Dom0 commands:** `send-file <src_dom> <dst_dom> <path> [--force-override]` and `vm-file-diode-test`
(prints `HVOS_FILE_DIODE_OK`). Guest helpers: `/usr/local/bin/hvos-send <file>` /
`/usr/local/bin/hvos-recv` (atomic `.part` -> `rename` into the target with `0600`).

## Batch 38 (card 38.1): `Hc::DomSnapshotOp = 49` & VM Snapshot / Dirty-Page ABI

**`Hc::DomSnapshotOp = 49`** (dom0-only, privileged): `rdi = op` (`SnapshotOp`), `rsi = dom_id`.
The remaining registers are op-dependent: for `SnapQuiesce`/`SnapResume`/`SnapDirtyArm`/`SnapDirtySync`,
`rdx = GPA` of an optional `SnapshotStatus` struct in `dom0` RAM (`0` to skip). For `SnapCapture` /
`SnapRestore`, `rdx = GPA` of the snapshot image buffer (capacity in `r10`); no status is written
(the return value carries the result).

**`SnapshotOp` values (in `rdi`):**
| Value | Constant | Description |
|-------|----------|-------------|
| 0 | `SnapQuiesce` (`SNAP_QUIESCE`) | Pause the target domain's vCPUs at a clean VMEXIT boundary. |
| 1 | `SnapResume` (`SNAP_RESUME`) | Unpause the target domain's vCPUs. |
| 2 | `SnapCapture` (`SNAP_CAPTURE`) | Serialize vCPU VMCB architectural + control state (GPRs/RIP/RSP/RFLAGS/CR0-CR4/EFER/segments/GDTR/IDTR) + LAPIC + GPA-ordered guest RAM + SHA-256 digest into the caller buffer; returns total image bytes (card 38.1). |
| 3 | `SnapRestore` (`SNAP_RESTORE`) | Validate magic/version/bounds/SHA-256, allocate frames, map NPT pages, hydrate vCPU + RAM + virtual IRQ state; returns the new domain id (card 38.1). |
| 4 | `SnapDirtyArm` (`SNAP_DIRTY_ARM`) | Enable NPT/EPT write-tracking / dirty-bitmap scan. (`-ENOSYS` stub until 38.2.) |
| 5 | `SnapDirtySync` (`SNAP_DIRTY_SYNC`) | Harvest dirty GPA bitmap & reset write-protect bits. (`-ENOSYS` stub until 38.2.) |

**`SnapshotHeader` (88 bytes, `#[repr(C)]`, 8-aligned):** `magic [u8;8]` (`b"HVSNAP01"`),
`version u32` (`SNAPSHOT_VERSION = 1`), `dom_id u32`, `trust_zone u8` + `_pad [u8;7]`,
`vcpu_count u32`, `mem_pages u64`, `vcpu_state_offset u64`, `mem_offset u64`, `sha256 [u8;32]`
(digest of everything after the header). `SNAPSHOT_MAGIC = b"HVSNAP01"`.

**`VcpuSnapshotState` (288 bytes, `#[repr(C)]`, 8-aligned):** per-vCPU architectural state —
`vcpu_id u32`, `state u32` (`VCPU_STATE_*`), GPRs (`rax..r15`), `rip`, `rsp`, `rflags`, `cr0/cr2/
cr3/cr4`, `efer`, segment selectors (`cs/ds/es/ss/fs/gs` `u16`), `gs_base/fs_base/kernel_gs_base`,
`gdtr_base/idtr_base`, `gdtr_limit/idtr_limit`, `tr_sel/ldtr_sel`, `lapic_base`, `lapic_svr`,
`lapic_tpr`, `irr`, `isr`.

**`SnapshotStatus` (32 bytes, `#[repr(C)]`, 8-aligned):** structured per-op status — `result i32`
(`0` success or negative `errno`), `op u32`, `dom_id u32`, `total_bytes u64`, `vcpu_count u32`,
`dirty_pages u32`.

**Snapshot image layout (card 38.1, `crates/kernel/src/snapshot.rs`):** a single contiguous buffer —
`SnapshotHeader` at offset 0, `vcpu_count × VcpuSnapshotState` at `vcpu_state_offset`, then the
`mem_pages × 4 KiB` guest-physical RAM pages at `mem_offset` in deterministic GPA order. The
header `sha256` covers everything AFTER the header (vCPU blob + RAM image). `SnapCapture` requires
the target to already be `DomState::Paused`/`Status::Ready` (`-EBUSY` otherwise), validates buffer
capacity (`-ENOMEM`), and leaves the target untouched. `SnapRestore` validates magic/version/offsets/
`mem_pages` bounds (`-EINVAL`) and recomputes the digest BEFORE allocating any frame (tamper →
`-EINVAL`, zero leaks), then allocates a fresh domain (`try_create_empty`), copies guest RAM back in
GPA order, hydrates the vCPU (VMCB + software GPR frame + `Vlapic`/`GuestMsrs`), and inserts it
under a new id at `DomState::Paused`/`Status::Ready` — resumable from the exact checkpointed
`RIP`/`RSP`. Both `SnapCapture` and `SnapRestore` emit a `TRACE_SNAPSHOT` flight-recorder event.

**Trace event:** `TRACE_SNAPSHOT = 10` records `(op, target_dom_id, result)` for every snapshot op.

**Dom0 commands:**
- `snapshot-abi-test` (card 38.0): creates a flat 1 MiB domain, drives `SnapQuiesce`/`SnapResume`
  pause-state toggling, verifies `SnapDirtyArm`/`SnapDirtySync` return the structured `-ENOSYS`
  stub and an unknown op returns `-EINVAL`, with zero leaked frames (`HVOS_SNAPSHOT_ABI_OK`).
- `vm-snapshot-test` (card 38.1): spawn a 1024 KiB flat `snap` counter-loop domain, run a bounded
  slice, quiesce, capture an `HVSNAP01` image into dom0 RAM, verify header magic/version + the
  post-header SHA-256 digest, destroy the original (frames return to baseline), reject a
  byte-flipped copy (`-EINVAL`, zero leaks), restore a fresh domain and prove it resumes from the
  exact checkpointed `RIP`/counter (the restored domain `d3` prints the *next* counter tick),
  teardown with zero leaked frames (`HVOS_VM_SNAPSHOT_OK`).

## Batch 38 (card 38.2): NPT/EPT Dirty-Page Tracking & Persistent Snapshot Store

**`SnapDirtyArm` (`SNAP_DIRTY_ARM = 4`, `rdi = op`, `rsi = dom_id`):** clears the `RW` bit on
every leaf 4 KiB NPT PTE covering the target domain's RAM, records the armed state and a fresh
dirty bitmap (one bit per 4 KiB guest page) in the kernel snapshot module, and flushes the domain's
NPT TLB. Returns the guest page count on success. AMD NPT has no hardware accessed/dirty bit, so
tracking is write-protect based.

**Write-fault harvest (`snapshot::on_write`, wired in the `sched.rs` `EXIT_NPF` handler):** a guest
store to a write-protected page faults with a write NPF; the handler marks that page dirty, restores
its `RW` bit, and lets the store re-execute. A page faults at most once per round (it stays writable
until the next arm/sync), so the guest never traps infinitely.

**`SnapDirtySync` (`SNAP_DIRTY_SYNC = 5`):** `rdi = op`, `rsi = dom_id`, `rdx = GPA` of the dirty
bitmap buffer (receives `mem_pages/8` rounded-up bytes, one bit per page), `r10 = GPA` (optional) of
a 32-byte `SnapshotStatus` whose `dirty_pages` field is the harvested count (and `total_pages` is
carried in `vcpu_count`). Returns the dirty page count, clears the bitmap, and **re-arms**
(write-protects) every RAM leaf for the next round. `cleanup_dirty_domain` (called from
`dom_destroy`) drops the tracking state.

**Persistent snapshot store (`dom0`, reachable over `crates/dom0-rt/src/shell.rs`):** snapshots are
persisted to the host `virtio-blk` disk (`persist0`, `Hc::HostBlkIo`), surviving domain teardown.
Sector 0 holds a 512-byte superblock: magic `b"HVOSNAPST01"`, an entry count byte, then up to 8
entries of `name[16]`, `byte_len u64` (LE), `start_sector u64` (LE), `trust_zone u8`, `sha256[32]`.
Snapshot images follow at 4 KiB-aligned sector offsets. Choosing `persist0`/`HostBlkIo` over the
`10.0.2.100` `HttpResponder` transport is deliberate: `dom0` has no TCP/HTTP client stack, and the
card permits either (`...and/or persist0 virtio-blk store`).

**Dom0 commands (card 38.2):**
- `vm-save <dom_id> <name>`: `SnapQuiesce` → `SnapCapture` → SHA-256 verify → persist the
  `HVSNAP01` image to `persist0` (8-sector `HOST_BLK_WRITE` chunks + `HOST_BLK_FLUSH`), then update
  the sector-0 directory.
- `vm-restore <name> [WORK|VAULT|DISP]`: read the directory, fetch the image, `SnapRestore` a fresh
  domain, bind its trust zone, and resume it.
- `vm-snapshots`: list stored snapshot names, byte sizes, and SHA-256 prefixes.
- `vm-migrate-test`: capture a base checkpoint, `SnapDirtyArm`, resume so the `snap` guest mutates
  its counter sentinel page (`0xA0000`) + message byte, quiesce, `SnapDirtySync` (assert
  `0 < dirty_pages < total_pages` and the counter page is set), restore `dst` and resume to prove
  byte-exact RAM + exact register continuity (`HVOS_VM_MIGRATION_OK`).

## Batch 38 (card 38.3): Workstation UX polish (`FOCUS_DRAW_SPLASH = 16`, `HOST_BLK_GUI_INFO = 7`)

No new hypercall *number* beyond `Hc::DomSnapshotOp = 49`; card 38.3 adds two dom0-only sub-ops to
existing multiplexed calls:

- `Hc::DomSetFocus = 34` op `FOCUS_DRAW_SPLASH = 16` (dom0-only): `rdi` = GPA of a 24-byte
  `SplashReq` (`x`, `y`, `w`, `h` viewport rect + `label[12]`/`label_len`). Renders
  `Booting [<label>] desktop...` centered in that rect so a tab whose guest has not flushed a GPU
  scanout yet never shows a blank pane. Returns non-zero pixels written (`NoEnt` without a host fb).
- `Hc::HostBlkIo = 38` op `HOST_BLK_GUI_INFO = 7` (dom0-only): returns the sector count of the
  attached read-only `gui-rootfs.ext4` (`VIRTIO_BLK_F_RO`) drive, or `NoEnt` when absent. Lets the
  bare `vm-alpine-desktop` dispatcher detect a GUI workstation host (NVMe/persist0 + `gui-rootfs`)
  without spawning a guest probe.

The Cyber-Druid `32px` top HUD (`FOCUS_DRAW_TABS`) now draws compact right-aligned hotkey hints
(`Ctrl+1..3 | Ctrl+Shift+D | Ctrl+Shift+C/V | Ctrl+Shift+Q`) at the lowest priority — they drop
first when the telemetry HUD or `[CLIP: …]` badge occupies the right edge on a narrow bar.

## Batch 39 (card 39.0): `Hc::DomPkgOp = 50` — `hvpkg` Package Manifest ABI

**`Hc::DomPkgOp = 50`** (dom0-only, privileged): the `hvpkg` package registry. Entries are keyed
by `(owner_dom_id, name)` and store the manifest metadata only (name, version, digest, zone mask,
payload length) — never the payload bytes. Every call emits a `TRACE_PKG` flight-recorder event.

| Register | `rdi` | `rsi` | `rdx` | `r10` | `r8` | `r9` |
|---|---|---|---|---|---|---|
| argument | `PkgOp` | owner `dom_id` (`0` = caller) | GPA of `PkgHeader` | GPA of payload | payload capacity | trust zone (`TrustZone` value) |
| result | `Register`/`Verify`/`Remove` -> `0`, `Query` -> bytes written (96), `Audit` -> live entry count | | | | | |

`PkgOp` (u64): `Register = 0`, `Query = 1`, `Verify = 2`, `Audit = 3`, `Remove = 4`.
`Query`/`Remove` take `rdx` = GPA of a 32-byte name (no header needed); `Query` writes a
`PkgInfo` to `r8`, `Audit` writes a `PkgAudit` to `r8`.

**`PkgHeader`** (`104` bytes, `#[repr(C)]`): `magic = b"HVPKG01\0"`, `version = 1`,
`flags` (reserved 0), `allowed_zones_mask`, `payload_len` (`<= PKG_PAYLOAD_MAX = 262_144`),
`name[32]`, `pkg_version[16]`, `sha256[32]` covering exactly the `payload_len` payload bytes.

**Trust-zone mask:** `PKG_ZONE_WORK = 1<<0`, `PKG_ZONE_VAULT = 1<<1`, `PKG_ZONE_DISP = 1<<2`,
`PKG_ZONE_ALL = 7`. `TrustZone::Dev` (3) has no package bit — a manifest cannot authorize the
driver domain. `Register` rejects a zone not named in `allowed_zones_mask` with `-EPERM`.

**Errors:** bad magic/version, empty or out-of-range zone mask, `payload_len` beyond
`PKG_PAYLOAD_MAX`/capacity, an empty name or a SHA-256 mismatch -> `-EINVAL`; zone-mask denial ->
`-EPERM`; duplicate `(dom_id, name)` -> `-EEXIST`; full table -> `-ENOMEM`; missing entry
(`Query`/`Verify`/`Remove`) -> `-ENOENT`; unknown `PkgOp` -> `-EINVAL`. `dom_destroy` drops every
entry owned by the destroyed domain (`crates/kernel/src/pkg.rs::cleanup_domain`).

**Trace event:** `TRACE_PKG = 11` records `(op, owner_dom_id, encoded result)` per call.

**Smoke test:** `dom0> pkg-abi-test` (flat 1 MiB domain, `-m 512M` gate) verifies
`HVOS_PKG_ABI_OK ... free=` before == after and zero `TRACE_FAULT`.

**[GUI] eth0 auto-bringup (card 39.0):** the guest `/init` `hvos_gui=openbox` arm now runs
`ip link set lo up` and `ip link set eth0 up && udhcpc -i eth0 -b -q` in the background, then
polls up to 15 s for the `10.0.2.15` lease and prints `HVOS_GUI_NET_OK ip=10.0.2.15`. dom0's
live workstation loops (`run_alpine_gui_live`) already pump the SLIRP uplink, so `[GUI]` tabs
have networking on boot with no manual shell setup.

## Batch 40 (card 40.0): `PkgHeader` payload-format & hook flags, multi-chunk File Diode streaming

**`PkgHeader.flags` format bits (card 40.0):** bits `0..=3` carry the payload format code and bit
`4` the run-hook request:

| Constant | Value | Meaning |
|---|---|---|
| `PKG_FMT_RAW` | `0` | Payload is wrapped verbatim (pre-built `.apk`/`.tar.gz`/raw file bytes). |
| `PKG_FMT_TAR_GZ` | `1` | Payload is a `.tar.gz` overlay archive to be unpacked into the guest `/`. |
| `PKG_FMT_APK` | `2` | Payload is an Alpine `.apk` bundle (offline `apk add --allow-untrusted --no-network`). |
| `PKG_FMT_MASK` | `0xF` | Bit mask covering the format code (`flags & 0xF`). |
| `PKG_FLAG_RUN_HOOK` | `1 << 4` | Run the package's post-install hook after unpack/install. |

`PkgHeader::pkg_format() -> u32` returns `flags & PKG_FMT_MASK`; `PkgHeader::has_run_hook() ->
bool` returns `flags & PKG_FLAG_RUN_HOOK != 0`. The header layout is unchanged (still 104 bytes,
`flags` at offset 12) so Batch 39 bundles (`flags == 0`, i.e. `PKG_FMT_RAW`, no hook) remain valid.

**`cargo xtask pack-hvpkg` (host, card 40.0):** builds a deterministic `HVPKG01` bundle
(`PkgHeader` + payload). `--name`/`--version`/`--zones <work,disp,vault>` set the manifest fields;
`--format raw|tar.gz|apk` sets the `PKG_FMT_*` bits; `--run-hook` sets `PKG_FLAG_RUN_HOOK`;
`--input <file_or_dir>` is the payload source (a directory is deterministically archived into a
`.tar.gz` with sorted, zeroed-mtime/uid/gid/uname/gname entries); `--out <path.hvpkg>` writes the
bundle; `--verify <file.hvpkg>` re-parses and round-trip-validates magic/version/zones/length and
recomputes the SHA-256 digest.

**Multi-chunk File Diode streaming (card 40.0):** `dom0-rt` (`shell.rs`) `hvpkg_stream_diode`
splits a multi-page `HVPKG01` bundle (64 KiB–512 KiB+) into sequential 4 KiB chunks
(`PKG_DIODE_CHUNK = 4096`), framing each chunk's sequence number into the diode filename
(`chunk-<seq>/<total>`), staging then receiving it back via `Hc::DomFileDiodeOp` and comparing
byte-for-byte, with whole-bundle SHA-256 verification against `PkgHeader.sha256` before streaming.
All scratch buffers stay in safe dom0 GPA memory (`PKG_MC_BUF_GPA = 0x01B4_0000`, above the RW
`.bss`/`.got` segment which ends ~`0x0189_1270`, and below the `0x01FF_0000` stack top).

**Extended `persist0` package cache (card 40.0):** the multi-chunk bundle cache lives at LBAs
`40_100..=42_148` (`PKGCACHE_EXT_DIR_SECTOR = 40_100` directory with magic `b"HVPKGCACHE02"`,
`PKGCACHE_EXT_DATA_SECTOR = 40_101`, `PKGCACHE_EXT_DATA_SECTORS = 2048` data sectors = 1 MiB),
leaving the `HVOSNAPST01` snapshot store (sectors `0..39999`) and the backward-compatible small
`PKGCACHE` (sectors `40_000..40_008`) untouched. `hvpkg cache` stores a multi-chunk blob there and
`hvpkg install --offline` / `pkgcache_ext_load` reads + re-verifies it.

**Trace events:** none new — `TRACE_PKG = 11` (card 39.0) and `TRACE_DIODE = 9` (card 37.2) already
cover `DomPkgOp` and `DomFileDiodeOp` respectively.

## Batch 40 (card 40.1): guest `/sbin/hvpkg-agent` unpack & real-guest delivery

No new hypercall numbers or struct layouts. Card 40.1 adds the guest side of the package pipeline:
- `/sbin/hvpkg-agent` (a POSIX `sh` daemon injected into the Alpine rootfs by `build-alpine-guest`,
  launched from `/sbin/init` when the cmdline carries `hvos_hvpkg_agent=1` — dom0 sets it only for
  `[WORK]`/`[DISP]`, never `[VAULT]`) polls the existing vsock inbox (`Hc::DomFileXfer` `XFER_PUSH`
  → guest `xfer_in`, pulled by `/usr/local/bin/hvos-recv` `GET` on CID 2 port 1236), reassembles
  `.meta`/`chunk-<seq>`/`.end` frames into an `HVPKG01` bundle, verifies the literal `HVPKG01` magic
  and `sha256sum(payload)` against the `PkgHeader` digest, then unpacks `PKG_FMT_TAR_GZ` (running the
  `PKG_FLAG_RUN_HOOK` post-install script) or `PKG_FMT_APK` (offline `apk add --allow-untrusted
  --no-network`), printing `HVPKG_GUEST_INSTALLED <name>` and recording
  `/var/lib/hvpkg/<name>.installed`.
- dom0 (`shell.rs`) `hvpkg_real_deliver` frames a bundle (header + payload, `<= 4080`-byte pieces
  each `<= 4092` so one guest `GET` delivers a whole frame) and pushes each frame followed by a
  bounded `DomUnpause` slice budget so the single-slot inbox drains between frames.

## Batch 40 (card 40.2): pre-built daily-driver catalog & extended offline cache

No new hypercall numbers or struct layouts (the `PKG_FMT_*`/`PKG_FLAG_RUN_HOOK` flags and the
`40_100..=42_148` extended cache were introduced in card 40.0). Card 40.2 adds, above the ABI:
- `xtask/src/catalog.rs` (host): a single source of truth that generates the four curated
  daily-driver bundles (`htop 3.3.0-r0`, `curl 8.14.1-r3`, `nano 8.2-r0`, `tmux 3.5a-r0`) as
  deterministic `PKG_FMT_TAR_GZ | PKG_FLAG_RUN_HOOK` overlays; `build-alpine-gui`/`ensure_gui_rootfs`
  stage the full `.hvpkg` bundles to `target/hvpkg-repo/` (served by `HttpResponder` `/pkg/index` +
  `/pkg/<name>-<ver>.hvpkg`) and the raw `.tar.gz` payloads to `target/linux-guest/` (embedded in
  dom0's in-ROM `pkg_repo` catalog via `include_bytes!`, since dom0 has no HTTP client).
- `hvpkg search` lists the three fixtures plus the four daily-drivers (with `format=`); `hvpkg cache
  [<pkg>|--all]` writes multi-chunk bundles to the extended `persist0` cache via `pkgcache_ext_store`;
  `hvpkg install --offline` reads the extended cache first (`pkgcache_ext_load`) and falls back to the
  small `40_000..40_008` cache. `hvpkg-catalog-test` (and `scripts/gate-40.2.sh`) deliver the cached
  `htop` bundle to a `[WORK]` Alpine guest via `hvpkg_real_deliver` and verify `/usr/local/bin/htop`
  runs (`HVOS_HVPKG_CATALOG_OK`, zero leaked frames, zero `TRACE_FAULT`).

## Batch 41 (card 41.0): TemplateVM & copy-on-write overlay ABI

`Hc::DomTemplateOp = 51` binds an immutable OS template plus writable CoW/`/home` `persist0` block
slices to an AppVM. Register convention (mirrors `Hc::DomPkgOp`):

| Register | Meaning |
|---|---|
| `rdi` | `TemplateOp`: `Bind=0`, `Query=1`, `ResetCow=2`, `Unbind=3`, `Stats=4` |
| `rsi` | target domain id (`0` = the caller) |
| `rdx` | GPA of a `TemplateInfo` (`Bind` input / `Query` output) |
| `r9`  | trust zone of the target domain (low byte; a `TrustZone` *value* 0=WORK/1=VAULT/2=DISP/3=DEV, never a `PKG_ZONE_*` bit) |

Results: `Bind`/`Unbind` -> `0`, `Query` -> `80` (bytes of `TemplateInfo`), `ResetCow` -> the new
`cow_generations`, `Stats` -> the active binding count. Unknown op -> `Inval`.

`TemplateMode` (`TemplateInfo.mode`): `ReadOnlyBase=0` (immutable template rootfs, all LBA fields
must be zero), `CowPersist=1` (`[WORK]`/`[VAULT]` only; non-zero, disjoint CoW + `/home` slices),
`CowVolatile=2` (`[DISP]` only; every LBA field must be zero).

Kernel policy (`crates/kernel/src/template.rs`, enforced before any state change):
- Caller must be `dom0` or hold `CAP_DOM_MANAGE` (`1 << 7`, outside `CAP_ALL`) -> else `Perm`
  (audited via the existing deny ring).
- `CowPersist` outside `WORK`/`VAULT` -> `Perm`; zero or overflowing slice lengths, self-overlapping
  CoW/`/home` slices, or persistent LBAs on `CowVolatile`/`ReadOnlyBase` -> `Inval`.
- A persistent slice overlapping a *different* live domain's CoW or `/home` slice -> `Busy`; a full
  table (16 entries) -> `NoMem`; unknown target domain on `Bind` -> `NoEnt`.
- `ResetCow` requires a CoW binding (`Inval` for `ReadOnlyBase`/unbound) and bumps `cow_generations`
  by one; `/home` is never touched by this call (the delete of the upperdir delta is card 41.1/41.2).
- `unbind`/`Query` -> `NoEnt` when nothing is bound. `DomDestroy` drops the target's binding
  automatically (`template::cleanup_domain`), so slot and frame accounting return to baseline.

Persistent CoW/`/home` slices live at `persist0` LBAs `>= 43000` — clear of the `HVOSNAPST01`
snapshot store (`0..39999`), the small `PKGCACHE` (`40_000..40_008`) and the extended
`PKGCACHE` (`40_100..42_148`). The card-41.0 test uses `43000..45048` (CoW) and `45048..49144`
(`/home`).

Every call emits `TRACE_TEMPLATE = 12` (`TemplateOp` in `flags`, target `dom_id` in `arg0`, encoded
result in `arg1`). `dom0> template-abi-test` + `scripts/gate-41.0.sh` exercise the whole path
(`HVOS_TEMPLATE_ABI_OK`, `mem: free=` before == after, zero `TRACE_FAULT`).

## Batch 41 (card 41.1): slice-backed `virtio-blk` overlay devices & guest `overlayfs`

No new hypercall *number* beyond `Hc::DomTemplateOp = 51`; card 41.1 adds two dom0-only sub-ops to
the existing `Hc::DomSetDisk = 39` (`DomDevCtrl`) multiplexor, plus two new guest PCI `virtio-blk`
devices (`VirtioBlkSlice`):

- `DISK_ATTACH_COW_SLICE = 14` (dom0-only): `rdi = dom_id`. Reads the target's `DomTemplateOp` `Bind`
  binding (`CowPersist` only, else `-EINVAL`/`-ENOENT`) and exposes the persistent CoW upperdir slice
  (`cow_start_lba..cow_start_lba+cow_sectors`) as a **writable** slice-offset `virtio-blk` device at
  PCI `00:09.0` (BAR0 `0xC101`, `COW_GSI = 11` = `CONSOLE_GSI`, legacy vector `BLK3_IRQ = 0x49`).
  Returns the slice capacity in 512-byte sectors.
- `DISK_ATTACH_HOME_SLICE = 15` (dom0-only): same, but exposes the `/home` slice
  (`home_start_lba..home_start_lba+home_sectors`) at `00:0A.0` (BAR0 `0xC121`, `HOME_GSI = 12` =
  `VSOCK_GSI`, `BLK4_IRQ = 0x4A`).

Both slice devices are served by `VirtioBlkSlice` (`crates/kernel/src/virtio.rs`): a legacy
`virtio-blk` whose `T_IN`/`T_OUT`/`T_FLUSH` route straight to `host_blk::read`/`write`/`flush` at
`slice_start_lba + <guest sector>`, so guest writes go directly to the bound `persist0` region — no
guest-RAM copy, no frame log. The overlay and `/home` GSIs reuse the level-triggered `_PRT` lines
(GSI 11/12) exactly as `blk2`/`snd` do, avoiding any DSDT `_PRT` change.

Guest contract (initramfs `/init`, `hvos_cow=persist|volatile`): the read-only Alpine rootfs
(`/dev/vda`) is the overlay `lowerdir`; the CoW `upperdir`/`workdir` live on the persistent `/dev/vdc*`
CoW slice (`persist`) or a `tmpfs` (`volatile`); `/home` is the persistent `/dev/vdd*` slice (`persist`)
or a `tmpfs` (`volatile`). The slices are discovered by `/sys/block/vd*/size` (4096 = CoW, 8192 =
`/home`) so their `vd*` names may shift. `/sbin/init` (TERM_INIT) then stamps or verifies
`/home/work-secret.txt` + `/etc/cow-marker` depending on `hvos_cow_phase=write|check`, emitting
`HVOS_COW_MOUNT_OK`, `HVOS_COW_WRITE_OK`, `HVOS_COW_VOLATILE_OK`, `HVOS_COW_PERSIST_OK` on ttyS0.

The CoW/`/home` slices are pre-formatted ext4 images spliced into the QEMU `persist0` disk by
`xtask::qemu::create_persist_image` at LBAs `43000..47096` (CoW, 4096 sectors) and `47096..55288`
(`/home`, 8192 sectors) — deliberately NOT embedded in dom0, since doing so would push dom0's
`.rodata` past the `0x0180_0000` staging buffers. `dom0> vm-cow-overlay-test` +
`scripts/gate-41.1.sh` exercise the whole path (`HVOS_COW_OVERLAY_OK`, `mem: free=` before == after,
zero `TRACE_FAULT`).

## Batch 41 (card 41.2): `dom0> vm-template` manager & CoW-reset semantics

No new hypercall beyond `Hc::DomTemplateOp = 51`; card 41.2 builds the `dom0> vm-template` CLI on
top of the 41.0/41.1 surface. The built-in OS template catalog is `alpine-gui` (`template_id` 1) and
`alpine-base` (`template_id` 2). Each persistent AppVM "slot" reserves three `persist0` regions
(`TplSlot`): the CoW slice (`cow_lba`), the `/home` slice (`home_lba`), and a pristine CoW backup —
slot 0 is the card-41.1 pair (CoW `43000..47096`, `/home` `47096..55288`), backup at sector `55288`
(magic `b"HVOSCOWBK01"`) + `55289..59385`.

- `vm-template list`: prints the catalog plus, via `DomTemplateOp` `Query`/`Stats`, every live bound
  child AppVM — `dom`, `zone` (resolved from `DomSetCaps` `CAPS_GET`, since `TemplateInfo` has no
  zone field), `template`, `mode` (`cow-persist`/`cow-volatile`/`read-only`), `cow_lba`, `home_lba`,
  `cow_gen` — and the binding count.
- `vm-template clone <alpine-gui|alpine-base> <work|disp> [--slot N]`: spawns a template AppVM, sets
  the canonical `tabs::TrustZone::default_caps()`, and `Bind`s it. `work` = `CowPersist` on slot 0
  (CoW + `/home`, with `DISK_ATTACH_COW_SLICE`/`DISK_ATTACH_HOME_SLICE` attached); `disp` =
  `CowVolatile` (`tmpfs`, no persistent LBAs). Prints the new `dom_id` and leaves the domain `Ready`.
  The **first** `work` clone captures a pristine (empty `upper`/`work`) CoW image into the backup
  region via `Hc::HostBlkIo` 8-sector streaming (`COW_COPY_GPA = 0x01D8_0000`).
- `vm-template reset-cow <dom_id>`: streams the pristine CoW slice back from the backup over the live
  CoW slice (never zeroes it — the guest `mount -t ext4` would fail), then `ResetCow` bumps
  `cow_generations`. The `/home` slice is a separate LBA range and is never written, so `/home` data
  survives a root-delta reset. `[DISP]`/unbound domains and slots without a backup are rejected.

`vm-template-test` (`scripts/gate-41.2.sh`) drives the whole path — `list` → `clone alpine-gui work`
(writes `/home/keep-me.txt` + `/etc/wipe-me.txt`, `cow_gen=0`) → `reset-cow` (`cow_gen=1`, pristine
CoW restored) → respawn on the same slot (`keep-me` present, `wipe-me` gone) → `HVOS_VM_TEMPLATE_OK`
with `mem: free=` before == after and zero `TRACE_FAULT`. The guest phases (`hvos_cow=persist`
`boot`/`twrite`/`tcheck`) exist because the 41.1 `check` phase requires *both* markers and cannot
express "`/home` survived, `/etc` root-delta is gone".

## Batch 41 (card 41.3): end-to-end integration & `v3.2.0` closeout

`scripts/gate-41.3.sh` runs the whole Batch 41 lifecycle in one KVM q35 `-smp 4` session —
`template-abi-test` → `vm-cow-overlay-test` → `vm-template-test` — asserting `HVOS_TEMPLATE_ABI_OK`,
`HVOS_COW_OVERLAY_OK`, and `HVOS_VM_TEMPLATE_OK` with `mem: free=` before == after and zero
`TRACE_FAULT`. No further ABI surface is added; the full regression suite (`gate-41.0`..`41.3`,
`gate-40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, plus the `hv-abi`/`virtio-modern`/
`xtask` unit tests and `cargo fmt --all --check`) passes with zero leaked frames.

## Batch 42 (card 42.1): dirty-rect `virtio-gpu` scanout fast path

- `Hc::DomSetFocus = 34` op `FOCUS_BLIT_RECT = 17` (dom0-only, card 42.1): `rdi` = `dom0` GPA of a
  28-byte `FocusBlitRect` `{ dom_id, src_x, src_y, dst_x, dst_y, width, height }`. The kernel copies
  the `width x height` rectangle 1:1 from `dom_id`'s scanout resource at `(src_x, src_y)` into the
  host framebuffer at `(dst_x, dst_y)`, clipping against both the guest scanout rectangle and the
  host framebuffer. Returns the number of pixels copied; a zero-sized rectangle or one that misses
  the scanout wholly is `-EINVAL`, an unknown domain or a missing host framebuffer is `-ENOENT`.
  `dom0` stages the request at `DIRTY_RECT_GPA = 0x0181_5900`.
- `Hc::DomSetFocus = 34` op `FOCUS_TAKE_DIRTY_RECT = 18` (dom0-only, card 42.1): `rdi = dom_id`,
  `rdx = dom0 GPA` for a 24-byte `DirtyBounds { x, y, w, h, seq }`. Consumes (and clears) the
  bounding box of guest `RESOURCE_FLUSH` damage accumulated since the previous take and returns the
  dirty area in pixels (`0` when nothing is pending). `seq` is a monotonic count of scanout damage
  events. `dom0` stages the result at `DIRTY_BOUNDS_GPA = 0x0181_5A00`.
- `PerfStats` grows from 48 to 72 bytes: the six card-34.1 counters plus the pending damage box
  `dirty_x`, `dirty_y`, `dirty_w`, `dirty_h` and `dirty_seq` (`w`/`h` are `0` when nothing is
  pending). `FOCUS_PERF_STATS` still writes the struct to `rdx` and returns `0`.
- `Gpu2d` tracks two damage boxes: `dirty` (consumed by the eager `RESOURCE_FLUSH` blit, card 34.1)
  and `pending` (survives until dom0 consumes it with `FOCUS_TAKE_DIRTY_RECT`). Because the Linux
  virtio-gpu driver always flushes the whole resource, `pending` is fed by the exact pixel diff of
  the 1:1 native-viewport blit (first/last differing column per changed row); a scaled viewport or
  a partial flush with no pixel diff reports the flush rectangle. `mark_full_dirty` (tab switch via
  `FOCUS_SET`, viewport change, attach) marks both, so a full-repaint event always degrades the
  compositor fast path back to `FOCUS_BLIT_SURFACE`.
- The tabbed compositor tick consumes the focused guest's pending box: a bounded rectangle smaller
  than 75% of the viewport is blitted 1:1 with `FOCUS_BLIT_RECT`; anything larger (or a failed
  clipped blit) falls back to `FOCUS_BLIT_SURFACE`. Split mode is scaled and keeps the kernel flush
  path, and a pane still showing its boot splash keeps the full-surface splash-teardown blit.

## Batch 42 (card 42.0): detachable compositor sessions

No new hypercall number, opcode, struct, or `TRACE_*` kind is added. Detach/attach is a `dom0`
operator-lifecycle feature on the existing `Hc::DomDestroy` / `Hc::DomSetFocus` surface:

- `crates/virtio-modern/src/input.rs` gains `KeyAction::ShutdownDesktop` (`Ctrl+Shift+E`); `HidBridge`
  records `detach_req` (`Ctrl+Shift+Q`) separately from `shutdown_req` (`Ctrl+Shift+E` / `Ctrl+Alt+Q`).
- `crates/dom0-rt/src/shell.rs` stores the live `TabSession` plus `gui_dom`/`vault_dom`/`disp_dom` in a
  persistent `DesktopSession` while detached, so `Ctrl+Shift+Q` returns to `dom0>` **without** destroying
  the domains (their slice bindings and frames stay allocated). `dom0> vm-attach [--ticks N]` resumes the
  compositor loop (re-applying the tab layout), while `Ctrl+Shift+E`, `Ctrl+Alt+Q`, and
  `dom0> vm-session-stop` flush NVMe, destroy the tabs, release persist slots and return all frames.
- `dom0> desktop-detach-test` + `scripts/gate-42.0.sh` prove spawn → detach (`domain_alive` +
  `vm-template list`) → `vm-attach --ticks 10` → `vm-session-stop` → `vm-attach` reports no session with
  `HVOS_DESKTOP_DETACH_OK`, `mem: free=` before == after, and zero `TRACE_FAULT` (`kind=7`) entries.
- `hvsh` gains grouped `help` (`HelpGroup` / `Backend::help_groups()`); bare `help` lists operator groups
  and `help --tests` lists the verification catalogue.

## Batch 42 (card 42.2): `alpine-xfce` template template id & host audio probe

- The built-in `TemplateInfo` catalog (Batch 41/42 ABI) gains a third immutable template:
  `alpine-xfce` (`template_id = 3`). No `Hc::DomTemplateOp = 51` encoding change — `vm-template list`
  reports it alongside `alpine-gui` (1) and `alpine-base` (2), and `vm-template clone alpine-xfce work`
  uses the same `TemplateMode` / LBA-slice contract.
- Host-side environment knobs (not guest ABI):
  - `HVOS_GUI_TEMPLATE=xfce`: `xtask/src/qemu.rs` swaps `target/alpine-xfce/xfce-rootfs.ext4` into the
    read-only `gui0` drive (`virtio-blk`, `readonly=on`) in place of `gui-rootfs.ext4`. The guest
    `hvos_gui=xfce` arm probes `/dev/vd*` for `/usr/bin/xfce4-session` while `hvos_gui=openbox` probes
    `/usr/bin/openbox`, so the template volumes never shadow one another.
  - `HVOS_AUDIO_BACKEND=<none|pa|pipewire|sdl|alsa>` overrides the interactive host `-audiodev` probe
    (`pa` → `pipewire` → `sdl` → `alsa`, each validated against `qemu-system-x86_64 -audiodev help`);
    scripted headless gates keep deterministic `-audiodev none,id=snd0`.
- `dom0> xfce-desktop-test` boots `[GUI]` (`512 MiB`, 2 vCPUs, `SND_ATTACH`, `hvos_gui=xfce`), waits for
  the guest `HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1`, asserts >50000 painted
  pixels, tears down, and prints `HVOS_XFCE_DESKTOP_OK` with `mem: free=` before == after
  (`scripts/gate-42.2.sh`).

## Batch 42 (card 42.3): end-to-end integration & `v3.3.0` closeout

No further ABI surface is added. `scripts/gate-42.3.sh` runs the entire Batch 42 lifecycle in one KVM
q35 `-smp 4 -m 1536M` session with `HVOS_GUI_TEMPLATE=xfce` and a 280 MiB NVMe image:
`desktop-detach-test` → `gpu-dirty-rect-test` → `xfce-desktop-test`, asserting `HVOS_DESKTOP_DETACH_OK`,
`HVOS_GPU_DIRTY_RECT_OK`, `HVOS_REAL_XFCE_SESSION_OK`, and `HVOS_XFCE_DESKTOP_OK`, `mem: free=` before
== after, and zero `TRACE_FAULT` (`kind=7`) entries. The full regression suite (`gate-42.0`..`42.3`,
`gate-41.3`, `gate-40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, the `hv-abi` /
`virtio-modern` / `hvsh` / `xtask` unit tests, and `cargo fmt --all --check`) passes with zero leaked
frames, `handoff-baseline` is force-moved onto the clean closeout commit, and annotated tag `v3.3.0`
closes out Batches 0–42.

## Batch 43 (card 43.0): stable guest TSC clocksource & low-latency compositor scheduling

- CPUID: guest leaf 0 advertises `GenuineIntel` (Linux only trusts 0x15/0x16 on Intel); leaf
  `0x8000_0007` EDX bit 8 (invariant TSC); leaf `0x15` returns a 1 GHz crystal + EAX/EBX ratio for
  the calibrated `tsc_khz`; leaf `0x16` returns base MHz; leaf `0x4000_0010` keeps EAX=calibrated
  kHz / EBX=1_000_000. Linux guest cmdlines append `tsc=reliable clocksource=tsc`; guests report
  `HVOS_GUEST_CLOCKSOURCE_OK current=tsc available=tsc acpi_pm refined-jiffies jiffies`.
- Guest time: ACPI PM timer lanes `0x608..=0x60B` are derived from host RDTSC at the calibrated
  TSC kHz; vLAPIC timer deltas scale TSC cycles to the 1 GHz APIC bus; idle HLT waits host-side for
  the next vLAPIC deadline while servicing the host preemption timer.
- Dom0: `desktop_session_run`/`run_desktop_live` submit the focused tab's slices via
  `Hc::DomSmpRun` on spare APs (2 quanta/tick), throttle unfocused tabs (every 8 ticks), avoid
  tight poll spins, and skip zero-pixel `FOCUS_BLIT_SURFACE` blits/records. `hv-trace stats` adds
  per-kind counters (`[trace] kinds: k1=...`).
- `scripts/gate-43.0.sh` verifies `current=tsc`, idle CPU 0 trace delta, `xfce-desktop-test` +
  `vm-xfce-desktop` green, zero leaked frames, and zero `TRACE_FAULT`.

## Post-43.0 input fix (guest wakeup + relative pointer function)
- Guest wakeup: `dom_send_input`, `FOCUS_INJECT` and modifier release now raise `INPUT_GSI` through
  `Domain::raise_gsi` (honoring the IOAPIC redirection vector/destination and multi-vCPU vCPU
  targeting) and clear `d.halted`; `DomSmpRun` clears `child.halted` on submit. `hlt_wait_for_timer`
  wakes on `pending_virq`, `virq_backlog`, any latched vLAPIC IRR word (IOAPIC/PIC/virtio-input),
  or a UART RX IRQ.
- Pointer: dedicated `virtio-input` pointer function `00:0B.0` (`1af4:1052`, subsys `0x1101`,
  class `0x098000`, BAR4 `0xFE01_0004`, shared `INPUT_GSI = 14`) advertises `EV_REL`
  (`REL_X/REL_Y/REL_WHEEL`) + `EV_KEY` (`BTN_LEFT/BTN_RIGHT/BTN_MIDDLE`) under name
  `hvos virtio pointer`; Linux registers `/dev/input/event1` and Xorg's `hvOSPointer` evdev
  binding works. `DomSendInput` gains ops 5/6/7 (`INPUT_PTR_REL`, `INPUT_PTR_BTN_PRESS`,
  `INPUT_PTR_BTN_RELEASE`); `FOCUS_QUERY` sums keyboard + pointer delivered counts. The old ops
  0..4 still target `00:05.0` so legacy absolute-pointer guest tests stay unchanged.
- Dom0 `HidBridge::on_mouse` in tabbed mode forwards relative PS/2 deltas (`dy` inverted to Linux
  `REL_Y` positive-down) and button transitions to the pointer function, keeping `y < 36` top-bar
  clicks (launcher pill) local, suppressing presses over the top bar and forwarding releases so a
  button cannot stick. Legacy split-pane `HidBridge::new` tests keep the absolute path.
- Guest markers: Alpine/openbox/XFCE `TERM_INIT` prints `HVOS_INPUT_POINTER_OK dev=/dev/input/event1
  kbd=/dev/input/event0` once `/proc/bus/input/devices` lists both `hvos virtio keyboard` and
  `hvos virtio pointer`; `hvos_gui_profile=gui` prints `HVOS_GUI_PTR_DEVICE_OK` and reads
  `/dev/input/event1` (`HVOS_GUI_PTR_OK bytes=24`).

## Batch 43 (card 43.1): `sys-firewall` egress compartment

- `Hc::DomSetCaps(CAPS_AUDIT_LOG = 4)` (`rdi=4`, `rsi=source dom_id`, `rdx=op_code`,
  `r10=packed metadata`) appends a dom0-originated firewall denial to the kernel `SEC_AUDIT` ring.
  `op_code = 0x4301` (`FW_AUDIT_DENY`); `missing_cap` packs
  `(dst_ip << 32) | (zone << 24) | (proto << 16) | port`. `sec-audit` prints the existing
  `seq/dom/op/cap/tsc` row plus a decoded
  `  fw-deny dom=… zone=… dst=a.b.c.d proto=… port=…` line.
- Unprivileged `sys-firewall` domain (`crates/dom0-rt/src/sys_firewall.rs`, `CAP_ALL` without
  `CAP_NET_DRV`) is spawned by `TabSession` when `sys-net` is attached and by
  `sys-firewall-restart`; `NetFabric::pump_sysnet` checks each AppVM egress frame against the
  default-deny per-zone `FwPolicy` (45 shipped rules: gateway DNS/DHCP `10.0.2.2/31`, RFC1918
  denies `10/8`/`172.16/12`/`192.168/16`, external DNS `53` + HTTP/HTTPS `80/443`, VAULT deny-all),
  logs denials to `CAPS_AUDIT_LOG`, and relays allowed frames through the compartment to `sys-net`.
- `dom0>` CLI: `fw-rule list`, `fw-rule add <zone|dom_id> <allow|deny> <tcp|udp|any> <dst_cidr|any>
  <port|any>`, `fw-rule del <idx>`, `fw-rule reset`; `sys-firewall-restart`; `sys-firewall-test`
  (end-to-end gate command printing `HVOS_FIREWALL_OK`). `vm-session-stop` stops a persistent
  `sys-firewall` compartment; `TabSession::close_all` stops its own.
- `xtask/src/qemu.rs`: `HVOS_SLIRP_EXT=1` selects SLIRP `net=203.0.113.0/24` with external
  `guestfwd` responders at `203.0.113.10:{80,22,53}`; `xtask/src/iso.rs` adds
  `hvos_fwtest=work|disp|vault` guest checks; `scripts/gate-43.1.sh` verifies allowed egress,
  audited blocked-port/RFC1918 drops, `fw-rule add` permit, `fw-rule reset` deny, VAULT air-gap,
  `mem: free=` unchanged, and zero `TRACE_FAULT`.

## Batch 43 (card 43.2): `sys-vpn` WireGuard ProxyVM & Fail-Closed Kill-Switch

No new hypercall *number* or struct. Card 43.2 reuses `Hc::DomSetCaps(CAPS_AUDIT_LOG = 4)` with a
new audit `op_code` and adds a pure tunnel-crypto module plus an unprivileged relay compartment:

- `VPN_AUDIT_DENY = 0x4302` (in `crates/virtio-modern/src/firewall.rs`): a VPN-routed-zone frame
  attempted to reach `sys-firewall`/`sys-net` while the `sys-vpn` tunnel was down/unconfigured.
  `CAPS_AUDIT_LOG` records it with the same `missing_cap` packing as `FW_AUDIT_DENY`
  (`dst_ip << 32 | zone << 24 | proto << 16 | port`). `dom0> sec-audit` decodes it as
  `vpn-deny dom=… zone=… dst=a.b.c.d proto=… port=…`.
- `sys-vpn` tunnel compartment (`crates/dom0-rt/src/sys_vpn.rs`): an unprivileged flat relay
  domain (`CAP_ALL`, **no** `CAP_NET_DRV`) whose grant-backed `hvchan` page is mapped at
  `VPN_GPA = 0x0200_2000` (clear of `sys-net` `0x0200_0000` and `sys-firewall` `0x0200_1000`).
  `dom0` is the sole policy broker: it tunnel-encapsulates AppVM egress and relays it through the
  compartment, and the fail-closed kill-switch drops VPN-routed egress *before* it reaches
  `sys-firewall`/`sys-net` when the tunnel is down, so `zero` cleartext frames leak.
- WireGuard-style data framing (`crates/virtio-modern/src/vpn.rs`, included by path in dom0, no
  `alloc`): `TUNNEL_HEADER_LEN = 12` (`type = 4` u32le + 64-bit counter), `TUNNEL_TAG_LEN = 16`,
  `TUNNEL_INNER_MAX = 1544`, a deterministic key `TUNNEL_KEY` (test-only, no handshake) and a
  `[0u8;4] || counter_le` nonce. ChaCha20 (RFC 8439 §2.4.2) + Poly1305 (5×26-bit limbs, §2.5.2) +
  ChaCha20-Poly1305 AEAD (§2.8.2) are verified against the RFC test vectors; `tunnel_encap` /
  `tunnel_decap` produce/digest `header || ciphertext || tag`.
- Egress chain (`crates/dom0-rt/src/shell.rs`): `NetFabric::pump_sysnet` now takes
  `vpn: Option<&VpnVmSession>` and applies `vpn_filter_egress` (kill-switch + tunnel relay) before
  `fw_filter_egress` at the `sys-firewall` boundary, realising
  `AppVM -> sys-vpn -> sys-firewall -> sys-net`. VPN-routed zones are `WORK`/`DISP`/`GUI`/`DEV`;
  `VAULT` stays air-gapped.
- `dom0>` CLI: `vpn-status`, `vpn-up`, `vpn-down`, `sys-vpn-restart`, `sys-vpn-test`
  (`HVOS_VPN_OK`). `TabSession` holds a `vpn` field (torn down with `close_all`).
- `xtask/src/qemu.rs`: `UdpTunnelTerminator` (ephemeral UDP echo/count, unit-tested); a SLIRP
  `hostfwd=udp` rule is deliberately NOT added (it would bind the host endpoint and collide with
  the terminator's socket) — the gate exercises tunnel framing deterministically within `dom0`.
- `xtask/src/iso.rs` `hvos_gui=xfce` (deferred Firefox fix): mounts `/dev/shm` tmpfs (mode 1777) and
  exports `MOZ_DISABLE_CONTENT_SANDBOX=1` / `MOZ_DISABLE_RDD_SANDBOX=1`; the `.desktop` launcher
  `Exec=firefox-esr`.
- `scripts/gate-43.2.sh` verifies `vpn-up` tunneled WORK HTTP/DNS, `vpn-down` zero-cleartext
  kill-switch + `vpn-deny` audit, `vpn-up` restore, `mem: free=` before == after, and zero
  `TRACE_FAULT` (`kind=7`).

## Batch 43 (card 43.3): End-to-End Integration Gate & `v3.4.0` Closeout

- `scripts/gate-43.3.sh`: one KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=xfce` +
  `HVOS_SLIRP_EXT=1`) drives the whole Batch 43 stack in order: `xfce-desktop-test` (TSC
  clocksource + XFCE4), `vm-xfce-desktop --ticks 1500` -> `hv-trace clear` -> `vm-attach --ticks
  200` -> `hv-trace stats` (CPU 0 idle delta <= 60000) -> `vm-session-stop`; `fw-rule
  list/add/del` and `sys-firewall-test` (`fw-deny` audit entries for DISP TCP/22, RFC1918
  `10.0.2.100:80` and VAULT); `vpn-status` + `sys-vpn-test` (`HVOS_VPN_OK`, `vpn-deny` audit
  entries, exactly two kill-switch-free WORK HTTP runs) and the `vpn-up`/`vpn-status`/
  `sys-vpn-restart`/`vpn-down` CLI lifecycle. Asserts `mem: free=` before == after and zero
  `TRACE_FAULT` (`kind=7`).

## Batch 44 (card 44.0): `debian-13` (`trixie`, `glibc`) template

No new hypercall or ABI change. The template is selected from the host side and the existing
`Hc::DomTemplateOp = 51` `Bind` / `Hc::DomSetDisk` ops are reused.

- `xtask` `build-debian-trixie [--force]` (`xtask/src/debian_trixie.rs`): builds
  `target/debian-trixie/trixie-rootfs.ext4` (384 MiB ext4, 0:0-owned via `fakeroot mke2fs -d`)
  from the Debian 13 `trixie` `amd64` `Packages.gz` closure (`bash`, `ca-certificates`, `curl`,
  `iproute2`, `wireguard-tools`, `libc6`, `util-linux`, `mount`, …), with `/sbin/init`
  (`hvos_cow_phase=write|check` -> `HVOS_DEBIAN_PHASE_{WRITE,CHECK}_OK`), a dynamically-linked
  `/usr/local/bin/hvos-glibc-probe` (`HVOS_DEBIAN_GLIBC_OK version=2.41`), a static
  `/usr/local/bin/hvOS-poweroff`, and `/etc/hvos-debian-release` as the overlay-probe marker.
- `HVOS_GUI_TEMPLATE=debian` (`xtask/src/qemu.rs` `gui_rootfs_image()`): attaches
  `target/debian-trixie/trixie-rootfs.ext4` as the read-only `gui0` drive in place of
  `gui-rootfs.ext4` / `xfce-rootfs.ext4`.
- Guest initramfs (`xtask/src/iso.rs` `REAL_INIT`, `hvos_cow=persist`): `hvos_tpl=debian` makes it
  scan `/dev/vd*` for `/etc/hvos-debian-release` + `/sbin/init` and use that volume as the
  `overlayfs` `lowerdir` (instead of `/dev/vda`), with the existing `persist0` CoW upperdir
  (`/dev/vdc`, 2 MiB) and persistent `/home` slice (`/dev/vdd`, 4 MiB).
- `dom0> vm-template list` prints `debian-13(id=4,glibc)` alongside the three Alpine templates;
  `vm-template info debian-13` prints `family=debian libc=glibc` and its rootfs/slice layout;
  `vm-template clone debian-13 work` and `vm-app-create <name> debian-13` spawn a `[WORK]`
  `CowPersist` AppVM (attaching `DISK_ATTACH_GUI_RO` + `DISK_ATTACH_COW_SLICE` +
  `DISK_ATTACH_HOME_SLICE`) with the `hvos_tpl=debian` cmdline; `vm-debian-template-test` runs the
  clone → `reset-cow` → respawn cycle (`HVOS_DEBIAN_TEMPLATE_OK`).
- Deferred live-desktop fixes: `alpine-xfce` `/root` is `0:0`-owned (fakeroot-built image +
  `chown -R 0:0 /root` at boot) for `firefox-esr`; `hvos_gui=doom` / `Ctrl+Shift+D` finds
  `/usr/bin/fbdoom` + `/usr/share/doom/freedoom1.wad` (staged in `xfce-rootfs.ext4`; the guest
  `gui_dev` probe keys `hvos_gui=doom` on them).
- `scripts/gate-44.0.sh`: single KVM q35 `-smp 4 -m 1536M` session with `HVOS_GUI_TEMPLATE=debian`
  asserting the `debian-13` listing/info, `current_clocksource == tsc`, `HVOS_DEBIAN_GLIBC_OK`,
  `/home` persistence with rootfs CoW discard across restart, `mem: free=` before == after, and
  zero `TRACE_FAULT` (`kind=7`).

## Batch 44 (card 44.1): `sys-usb` isolated USB passthrough compartment

New hypercall `Hc::DomUsbOp = 52` (`UsbOp` sub-ops, card 44.1) backed by the heap-free hypervisor
USB registry (`crates/kernel/src/usb.rs`). The unprivileged `sys-usb` compartment
(`crates/dom0-rt/src/sys_usb.rs`, `CAP_ALL`, no host NIC/disk driver capability) is the only
domain allowed to call `UsbRegister`; `dom0` brokers attach/detach against the target's trust zone.

| Number | Name |
|---|---|
| 52 | DomUsbOp |

`Hc::DomUsbOp` (`rdi = op`, `rsi = packed (bus<<8)|dev`, `rdx = arg`, `r10 = zone/flags`):

| Op | Name | Arguments | Result |
|---|---|---|---|
| 0 | `UsbRegister` | `rdx` = GPA of `UsbDeviceReq` (296 B) | `0`; also permitted for an unprivileged `sys-usb` domain |
| 1 | `UsbAttach` | `rdx` = target dom_id, `r10` = `zone | (override_disp << 8)` | new `attached_dom`; `-EPERM` when zone denied (audited `USB_AUDIT_DENY`) |
| 2 | `UsbQuery` | `rdx` = GPA of `UsbDevice` (300 B) | bytes written; `-ENOENT` when not registered |
| 3 | `UsbList` | `rdx` = GPA of `UsbDevice[USB_MAX_DEVICES]`, `r10` = capacity | entry count |
| 4 | `UsbDetach` | `rsi` = device id | `0` (audited `USB_AUDIT_DETACH` when previously attached) |
| 5 | `UsbStats` | `rdx` = GPA of `UsbStats` (16 B) | `0` |
| 6 | `UsbReset` | — | `0` (clears registry + counters) |

- `UsbDeviceReq` (`#[repr(C)]`, 296 B): `bus, dev, class, kind` (4 × u8), `vendor_id, product_id`
  (u16), `dev_class` (u8), `desc_len` (u16), `descriptors[256]` (raw device+interface USB
  descriptor blob), `name[24]`, `name_len` (u8), pad.
- `UsbDevice` (`#[repr(C)]`, 300 B): the registry snapshot adding `attached_dom` (u32) and
  `attached_zone` (u8).
- `UsbStats` (`#[repr(C)]`, 16 B): `devices`, `attached`, `attaches`, `denies` (4 × u32).
- `USB_MAX_DEVICES = 16`, `USB_DESC_MAX = 256`, `USB_AUDIT_ATTACH = 0x4401`,
  `USB_AUDIT_DETACH = 0x4402`, `USB_AUDIT_DENY = 0x4403`. Audit `missing_cap` packs
  `bus << 24 | dev << 16 | zone << 8 | kind` (kind: 0=key, 1=storage, 2=HID, 3=hub, 4=other).
- Attachment policy (`crates/virtio-modern/src/usb.rs`, shared with dom0): `[VAULT]` and `[WORK]`
  allowed; `[DISP]` denied unless the explicit `usb-policy allow disp` override passes the
  override bit (`r10` bit 8); `[DEV]`/unknown denied. `sec-audit` decodes `usb-attach` / `usb-deny`
  / `usb-detach` rows.
- Compartment payload: offers a grant-backed `hvchan` page (`USB_GPA = 0x0200_3000`, ring A/B echo
  like `sys-firewall`), registers the enumerated QEMU xHCI test devices (`096e:0853` FIDO2/U2F
  key, `46f4:0001` USB mass-storage, `0627:0003` QEMU USB keyboard) with raw USB descriptor blobs,
  then echoes frames.
- `dom0>` CLI: `usb-ls`, `usb-attach <dom_id|zone> <bus:dev>`, `usb-detach <bus:dev>`,
  `usb-policy <status|allow disp|deny disp>`, `sys-usb-restart`, `sys-usb-test` (`HVOS_USB_OK`);
  `usb-attach` pushes the descriptor into the target AppVM's vsock inbox (`hvos-filexfer recv` ->
  `/tmp/hvos-usb-attached`), and a `hvos_usb_attach=<bus:dev>` guest arm verifies it
  (`HVOS_GUEST_USB_EXPOSED dev=...`). `vm-session-stop` also stops a persistent `sys-usb`.
- `scripts/gate-44.1.sh`: single KVM q35 `-smp 4 -m 1024M` session exercising `usb-ls`,
  `sys-usb-test`, CLI `usb-attach`/`usb-detach`/`sys-usb-restart`/`vm-session-stop`, `sec-audit`
  USB rows, `mem: free=` before == after, and zero `TRACE_FAULT` (`kind=7`).

## Batch 44 (card 44.2): at-rest storage encryption + ACPI S5 poweroff

New `Hc::DomSetDisk = 39` sub-ops (dom0-only; the target domain id is ignored, dom0 names
`PERSIST_ANCHOR_DOM = u32::MAX`):

- `CRYPT_POLICY = 20`: returns `1` while the encrypted `persist0` slices are locked, `0` unlocked.
- `CRYPT_UNLOCK = 21`: `rdx` = GPA of a passphrase buffer, `r10` = length `1..=128`; the kernel
  derives the 256-bit volume key (`crypt_blk::passphrase_to_key`, fixed ChaCha20 keyed hash, domain
  `b"hvos-persist0"`) and unlocks. Audited `CRYPT_AUDIT_UNLOCK = 0x4502` (`missing_cap` = byte len).
- `CRYPT_LOCK = 22`: zeroizes the in-memory key (volatile wipe) and re-engages locked state.
  Audited `CRYPT_AUDIT_LOCK = 0x4503`.
- `CRYPT_STATUS = 23`: writes a 32-byte `CryptStatus { locked: u32, active_slices: u32,
  verified: u64, failed: u64, key_present: u32, _pad: u32 }` to dom0 GPA `rdx`; returns `0`.
- `CRYPT_ENABLE_SLICE = 24`: `rdx` = slice start LBA, `r10` = `sectors | (selector << 32)`
  (`CRYPT_SLICE_HOME = 0`, `CRYPT_SLICE_COW = 1`); reads the 512-byte `HVOSCRYPTV01` volume header
  from the tail sidecar, verifies its Poly1305 MAC under the active key (`-EPERM` when locked /
  wrong passphrase / corrupt header) and registers the encrypted range.
- `CRYPT_TAMPER_SECTOR = 25` (gate-only): `rdx` = slice start LBA, `r10` = guest sector index; flips
  one byte in the raw ciphertext sector to prove tamper detection.
- `CRYPT_FORMAT_SLICE = 26`: `rdx` = slice start LBA, `r10` = `sectors | (selector << 32)`;
  encrypts a plain slice in place: seals every 512-byte sector with ChaCha20-Poly1305 (per-sector
  nonce from salt/slice id/generation/sector index, AAD = slice id + generation + sector index),
  writes the 16-byte Poly1305 tag to the per-slice tag sidecar and the header to the header
  sidecar, then registers the range. Requires an unlocked volume.
- `CRYPT_VERIFY_SECTOR = 27`: `rdx` = slice start LBA, `r10` = guest sector index; checks the
  Poly1305 tag of the raw ciphertext (`0` valid, `-EPERM` tampered/corrupt/locked, `-ENOENT` not in
  a registered range). A tag mismatch increments `failed` and audits `CRYPT_AUDIT_TAMPER = 0x4504`.

Encrypted slice layout (`start_lba..start_lba+sectors`, capacity unchanged: 4096 CoW / 8192 `/home`):
- every sector `start_lba + i` holds `ChaCha20-Poly1305` ciphertext of guest sector `i` (1:1);
- 16-byte Poly1305 tags live in the per-slice tag sidecar at `persist0` tail (`TAG_AREA_SECTORS =
  512`, two slots of 256 sectors: CoW slot 0, `/home` slot 1);
- the 512-byte volume header (`magic[12]="HVOSCRYPTV01" | version u32le | salt[8] | slice_id[16] |
  reserved | mac[16]`) lives in the 2-sector header sidecar at the tail (`cap-2 + selector`);
- locked-by-default: while locked, every read/write inside a registered encrypted range returns
  `VIRTIO_BLK_S_IOERR` (fail closed) and is audited `CRYPT_AUDIT_LOCKED = 0x4501`.

`sec-audit` decodes the crypt records: `crypt-locked dom=.. op=crypt-locked lba=..`,
`crypt-unlock dom=.. bytes=..`, `crypt-lock dom=..`, `crypt-tamper dom=.. lba=..`.

Bare-metal UEFI GOP handoff: `virtio_modern::gpu2d::sanitize_host_fb(pixels_len, width, height,
pitch)` validates the reported geometry (non-zero, `<= 16384`, `pitch % 4 == 0`, `pitch >= width *
4`, no overflow) and clamps the height to the mapped bytes; `crates/kernel/src/fb.rs` drops the
framebuffer (`None`) when validation fails so the compositor never paints out of bounds.

ACPI `S5` poweroff: `dom0> poweroff` performs an orderly teardown (stop detached session/AppVMs,
`sys-usb`, `sys-vpn`, `sys-firewall`, `sys-net`, destroy leftover domains, zeroize crypt keys) then
issues `Hc::Shutdown = 31`; the kernel's `arch_x86_64::cpu::acpi_s5_poweroff()` writes
`SLP_TYPa | SLP_EN` (`0x2000`) to `PM1a_CNT` `0x604` and `0xB004`/`0x4004` and falls back to the ISA
debug-exit port `0xF4` (`0x20`).

- `scripts/gate-44.2.sh`: single KVM q35 `-smp 4 -m 1024M` session exercising `crypt-status`
  (locked by default), `crypt-test` (locked fail-closed `HVOS_CRYPT_LOCKED_OK`, unlock, plaintext
  `/home` write `HVOS_CRYPT_WRITE_OK`, raw ciphertext scan `leak=0`, tamper rejection
  `tamper_detected=1`, restart persistence `HVOS_CRYPT_PERSIST_OK`, `HVOS_CRYPT_OK`), CLI
  `crypt-unlock`/`crypt-lock`, `sec-audit` crypt rows, `poweroff` -> ACPI S5 (`bye`, exit 0),
  `mem: free=` before == after, and zero `TRACE_FAULT` (`kind=7`).


## Batch 45 (card 45.0): `Hc::NetAttach = 53` & CMOS RTC wall-clock cmdline

- `Hc::NetAttach = 53` (dom0-only, `rdi = dom_id`): exposes the modern `virtio-net` PCI device
  (`00:06.0`, `1af4:1041`, BAR4 `0xFE00_8004`, GSI 15, MAC `52:54:00:12:34:<dom_id>`) on the
  target domain's virtual PCI bus. Returns `0`. The device is gated on the per-domain
  `net_present` flag: `[VAULT]` / `[DISP]` never get a NIC (`NetAttach` is only issued for
  `[1: GUI]` / `[2: WORK]`). Frames are moved by dom0 through `Hc::DomNetIo = 36`
  (`NET_TX_POP` / `NET_RX_PUSH` / `NET_STATS`) on the existing rings and relayed by the
  `TabSession::pump_net` path through `sys-firewall` -> `sys-net` -> QEMU SLIRP (default-deny
  per-zone policy: DNS `53/udp+tcp`, HTTP `80/tcp`, HTTPS `443/tcp` allowed; unauthorized ports
  and RFC1918 destinations denied + audited as `fw-deny`; `[VAULT]` air-gapped).
- **Host CMOS RTC**: `dom0` reads the host CMOS RTC (`0x70`/`0x71`, allowed for dom0 by the
  kernel's IOIO emulation) and decodes it with the pure `hv_abi::rtc::decode_cmos_epoch`
  (BCD/binary + 12h/24h conversion, `MIN_EPOCH = 1767225600`) and `hv_abi::rtc::days_from_civil`.
  Every Linux guest cmdline gets `hvos_rtc=<unix_epoch> hvos_epoch=<unix_epoch>`; the guest
  `/init` runs `date -u -s @<epoch>` (fallback `date -D %s -s <epoch>`) before starting apps so
  TLS certificates validate.
- **Guest auto-net**: `hvos_live_net=1` (+ `hvos_net_ip=<octet>`) makes the guest `/init` bring
  up `eth0` with the static SLIRP lease `10.0.2.<octet>` / `255.255.255.0`, default gateway
  `10.0.2.2`, `/etc/resolv.conf` `nameserver 10.0.2.3` (`HVOS_LIVE_NET_OK`); the
  `hvos_gui=xfce` path rebinds the resolver over the read-only template `/etc`
  (`HVOS_LIVE_NET_DESK_OK`). `vm-xfce-desktop` auto-wires `[1: GUI]` + `[2: WORK]` via
  `sys-firewall` -> `sys-net` (session-owned `NetVmSession`; torn down with `close_all`).
- **`dom0> vm-live-net-test`**: end-to-end gate (`HVOS_LIVENET_OK ...`) covering RTC sync,
  auto-net, HTTP egress, blocked port/RFC1918 `fw-deny` audits and `[VAULT]` air-gap.
- `scripts/gate-45.0.sh`: single KVM q35 session verifying guest clock >= 2026 epoch,
  `[1: GUI]`/`[2: WORK]` auto `eth0` + `/etc/resolv.conf` + HTTP fetch through
  `sys-firewall -> sys-net`, audited blocked port + RFC1918, `[VAULT]` air-gapped, clean
  teardown (`vm-session-stop`), `mem: free=` before == after and zero `TRACE_FAULT` (`kind=7`).

## Batch 45 (card 45.1): Desktop Audio Mixer (`AUDIO_MIX_OP = 16`) & `AudioMixerStats`

- `Hc::DomSetDisk` (`DomDevCtrl`) op `AUDIO_MIX_OP = 16` (dom0-only; `rdi = FOCUS_NONE`,
  `rdx` = optional GPA for `AudioMixerStats` (32 bytes), `r10` = mixer op):
  - `AUDIO_MIX_OP_QUERY = 0`: copies `AudioMixerStats` to `rdx` (if non-zero), returns `0`.
  - `AUDIO_MIX_OP_SET_MUTE = 1`: `r8 = 0` (unmute) or `1` (mute); returns the new mute state (`0`/`1`).
  - `AUDIO_MIX_OP_TOGGLE_MUTE = 2`: flips the global mute bit; returns the new mute state (`0`/`1`).
- `AudioMixerStats` (`#[repr(C)]`, 32 bytes):
  `focused_dom 0:u32, muted 4:u32, active_tabs 8:u32, stream_active 12:u32, frames_played 16:u64, muted_bytes 24:u64`.
- Focus-gated routing: `SND_PUMP` (`op = 13`) routes PCM from the focused domain (`focused_dom`)
  to the host AC97 sink when unmuted (`frames_played` advances) and discards PCM from background
  or muted tabs (`muted_bytes` / `HostAudioStats.muted_bg_bytes` advances) without blocking
  compositor frames across `Ctrl+1..3` tab switches.
- Guest ALSA routing: `alpine-xfce` template carries `/etc/asound.conf` (`pcm.!default` ->
  `hw:0,0` "VirtIO SoundCard"); `[1: GUI]` probes `/dev/snd/pcmC0D0p` with `aplay -q -D default`
  (`HVOS_DESKTOP_AUDIO_GUEST_OK`), and `[3: DISP*]` links `/etc/asound.conf` and launches
  `/usr/bin/fbdoom` with ALSA audio (`HVOS_DOOM_ALSA_ROUTE_OK`).
- `scripts/gate-45.1.sh`: single KVM q35 `-smp 4 -m 1536M` session running `vm-audio-tabs-test`
  + `hv-trace dump`, asserting `HVOS_REAL_XFCE_SESSION_OK`, `HVOS_DESKTOP_AUDIO_GUEST_OK`,
  `HVOS_DOOM_ALSA_ROUTE_OK`, `HVOS_AUDIO_TABS_OK`, `mem: free=` before == after, and zero
  `TRACE_FAULT` (`kind=7`).

## Batch 45 (card 45.2): Interactive Top-Bar Compartment Badges & Controls

- `TabBarReq.hud_telemetry` bit extension (zero struct size change — `TabBarReq` stays 112 B,
  backward-compatible with `pack_tab_hud`/`unpack_tab_hud`):
  - `TAB_HUD_COMP_VALID = 1 << 25` — marks compartment status bits valid (`unpack_tab_hud_comp`
    returns `None` when clear).
  - `TAB_HUD_NET_UP = 1 << 26` (`NET:UP` / `NET:DN`)
  - `TAB_HUD_FW_UP = 1 << 27` (`FW:ON` / `FW:OFF`)
  - `TAB_HUD_VPN_UP = 1 << 28` (`VPN:UP` / `VPN:DN`)
  - `TAB_HUD_USB_ATTACHED = 1 << 29` (`USB:ON` / `USB:OFF`)
  - `TAB_HUD_CRYPT_OPEN = 1 << 30` (`CRYPT:OPEN` / `CRYPT:LOCK`)
  - Helpers: `pack_tab_hud_comp(...)` / `unpack_tab_hud_comp(word)`.
- `sec-audit` VPN transition op codes (logged via `Hc::DomSetCaps(CAPS_AUDIT_LOG, dom_id, op, 0)`):
  - `VPN_AUDIT_UP = 0x4520` (decoded by `sec-audit` as `vpn-up dom=<id>`)
  - `VPN_AUDIT_DOWN = 0x4521` (decoded by `sec-audit` as `vpn-down dom=<id>`)
- Interactive top-bar hotkeys (`virtio_modern::input::KeyAction`) and matching click hitboxes
  (`virtio_modern::topbar::{TopBarHit, compute_topbar_hitboxes, hit_test_topbar}`):
  - `Ctrl+Shift+N` / `VPN` badge click (`KeyAction::VpnToggle` / `TopBarHit::VpnToggle`): live `vpn-up` / `vpn-down` with `sec-audit` logging.
  - `Ctrl+Shift+B` / `[+ DEB]` pill click (`KeyAction::DebTabNew` / `TopBarHit::AddDeb`): spawns a volatile CoW `debian-13` (`glibc`) AppVM tab directly in the active `TabSession`.
  - `Ctrl+Shift+U` / `USB` badge click (`KeyAction::UsbToggle` / `TopBarHit::UsbToggle`): toggles `sys-usb` token (`1:2`) attach/detach on the focused tab (enforcing trust-zone policy: `[DISP*]` denied with `usb-deny`, `[WORK]`/`[VAULT]` allowed with `usb-attach`/`usb-detach`).
  - `Ctrl+Shift+M` / `SND` badge click (`KeyAction::AudioMuteToggle` / `TopBarHit::SndToggle`): toggles `AUDIO_MIX_OP_TOGGLE_MUTE` and updates `SND:ON` / `SND:MUTE`.
- `scripts/gate-45.2.sh`: single KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=debian`)
  running `vm-topbar-test` + `sec-audit` + `hv-trace dump`, verifying `HVOS_TOPBAR_STATE_OK`,
  `HVOS_DEBIAN_GLIBC_OK`, `HVOS_TOPBAR_CTRL_OK`, all 5 `sec-audit` rows (`vpn-up`/`vpn-down`/
  `usb-deny`/`usb-attach`/`usb-detach`), `mem: free=` before == after, and zero `TRACE_FAULT`.

## Batch 45 (card 45.3): Real WireGuard UDP Peer Egress & `debian-13` Persistent `apt` Workflow

- **WireGuard UDP peer wire framing (`crates/virtio-modern/src/vpn.rs`)**: zero ABI hypercall
  struct changes. Outbound VPN-routed AppVM Ethernet frames are sealed into RFC 8439
  ChaCha20-Poly1305 WireGuard data packets (`WG_TYPE_DATA = 4`: `type: u32le || counter: u64le
  || ciphertext || tag[16]`), relayed across the unprivileged `sys-vpn` `hvchan` page, wrapped
  into outer Ethernet + IPv4 + UDP frames (`local_port = 51820` -> `peer_ip:peer_port`, RFC 1071
  IPv4 + RFC 768 UDP checksums), policy-checked/relayed through `sys-firewall`, and transmitted
  over `sys-net` -> QEMU SLIRP to the host `UdpTunnelTerminator`.
- **Anti-replay & fail-closed kill-switch (`VpnTunnelState`, `ReplayWindow`)**: 64-packet
  sliding-window replay filter (`would_accept` before AEAD open, `accept` only after Poly1305
  verification). When `vpn-down` is active or no peer endpoint is configured (`peer_port == 0`
  or `None`), `NetFabric::pump_sysnet` drops VPN-routed egress immediately before `sys-firewall`
  / `sys-net` (`leak_tx == 0`) and records `VPN_AUDIT_DENY` (`0x4302`, `vpn-deny`) in `sec-audit`.
  While the peer tunnel is active, inbound uplink IPv4 is accepted only when decapsulated from an
  authenticated WireGuard UDP reply from the configured peer (raw L2 ARP still passes).
- **SLIRP UDP peer discovery (`bootfile=wg:<port>`)**: under `HVOS_SLIRP_EXT=1`, `xtask`
  advertises the ephemeral host `UdpTunnelTerminator` loopback port in SLIRP's BOOTP `bp_file`
  field (`bootfile=wg:<port>`); `dom0-rt`'s `DhcpClient` parses `wg:<port>` into
  `DhcpLease.wg_peer_port`, so `sys-net` reaches the host peer at `203.0.113.2:<port>` ->
  `127.0.0.1:<port>` with zero port collisions across parallel test runs.
- **`debian-13` persistent `apt`/`dpkg` + UDP probe**: `xtask/src/debian_trixie.rs` stages
  dynamically-linked glibc `/usr/local/bin/hvos-wg-probe` and `DEBIAN_INIT` phases
  `hvos_wg_phase=down_write` / `up_check` mounting encrypted `persist0` slices (`/home` +
  bind-mounted `/var/cache/apt/archives` + `/var/lib/dpkg/status`).
- **`dom0> vm-wg-debian-test` & `scripts/gate-45.3.sh`**: single KVM q35 `-smp 4 -m 1536M`
  session (`HVOS_GUI_TEMPLATE=debian HVOS_SLIRP_EXT=1`) proving `vpn-down` fail-closed
  (`HVOS_WG_KILLSWITCH_GUEST_OK leaked=0`, `leak_tx=0`, `vpn-deny`), `crypt-lock` -> raw
  ciphertext check -> `crypt-unlock` -> restart persistence (`HVOS_DEBIAN_PERSIST_OK`), `vpn-up`
  real UDP peer round-trip (`HVOS_WG_PEER_OK`), `HVOS_WG_DEBIAN_OK`, `mem: free=` before == after,
  and zero `TRACE_FAULT` (`kind=7`).

## Batch 55: Bare-Metal Polling AHCI (`HostBlkIo` ops 8..=10) & ACPI S5 `poweroff`

- **New `Hc::HostBlkIo` ops (dom0-only):**
  - `HOST_BLK_AHCI_INFO = 8`: writes 128-byte `AhciInfo` (`#[repr(C)]`) to `buf_gpa` (`rsi`); returns `1` if an active SATA ATA disk is bound, `0` otherwise (callable even when no primary `host_blk` backend is active).
  - `HOST_BLK_AHCI_FORMAT = 9`: requires `rdx == HOST_BLK_AHCI_FORMAT_CONFIRM_MAGIC` (`0x4856_4F53_4148_4349`, `"HVOSAHCI"`) and a 64-byte `AhciFormatReq` at `buf_gpa` (`rsi`) matching `confirm_magic`, `expected_port` (`0..31` or `0xFF`), and `model_filter`; writes the 512-byte `HVOSAHCI` v1 FNV-1a header to LBA 0, issues `FLUSH CACHE EXT`, verifies byte-for-byte readback, and clears `safe_ro`. Refused with `-EPERM` when `hvos_safe_ro=1` hard-locks an unformatted disk or on port/model mismatch.
  - `HOST_BLK_AHCI_SET_SAFE_RO = 10`: toggles `safe_ro` on the AHCI disk (`rdx = 1` lock, `0` unlock when `HVOSAHCI` magic is present or `r10 == HOST_BLK_UNSAFE_OVERRIDE_MAGIC`).
- **Safeguard flags (`HOST_BLK_SAFEGUARD_STATUS` / `AhciInfo.safeguard_flags`):**
  - `HOST_BLK_FLAG_IS_AHCI = 1 << 3`
  - `HOST_BLK_FLAG_HARD_LOCKED_RO = 1 << 4`
- **Cmdline flags (`hv_abi::boot_policy::BootFlags`):**
  - `hvos_blk=auto|nvme|ahci|virtio` (`auto` prefers AHCI when `hvos_no_nvme=1` or no NVMe is present).
  - Unformatted AHCI disks always mount `safe_ro=1`; formatted `HVOSAHCI` disks unlock persistent disk slots even under bare-metal safe mode (`hvos_no_nvme=1 hvos_safe_ro=1`).
- **ACPI S5 `poweroff` (`hv_abi::acpi_s5`):** parses FADT (`FACP`) `PM1a_CNT_BLK`/`PM1b_CNT_BLK`/`SMI_CMD`/`ACPI_ENABLE` and DSDT/SSDT AML `\_S5_` (`SLP_TYPa`/`SLP_TYPb`), enables ACPI via `SMI_CMD` if `SCI_EN` is clear, writes `(SLP_TYP << 10) | (1 << 13)` to `PM1a_CNT_BLK` (and `PM1b_CNT_BLK` if non-zero), with QEMU shutdown ports as final fallback.

## AHCI Image Catalog (`HVOSCAT1`), Limine `stage:` Importer & LBA-Windowed Guest Binding

- **On-disk A/B catalog (`virtio_modern::ahci::Catalog`, 4096 bytes / 8 sectors per copy):**
  - Copy A lives at LBA `1..=8`, Copy B at LBA `9..=16` (strictly clear of LBA `0` `HVOSAHCI` superblock, LBA `24..26` `host-ahci-probe` scratch sectors, and all existing persistent slots in LBA `2048..526_336`).
  - Header (bytes `0..128`): `magic = b"HVOSCAT1"`, `version = 1`, `entry_count: u32`, `generation: u64`, `pool_start_lba: u64` (default `528_384` = 258 MiB, 1 MiB-aligned strictly past `2048 + 2 * 262_144`), `next_free_lba: u64`, `checksum: u64` (FNV-1a64 over the 4096-byte block with bytes `40..48` zeroed).
  - Entries (`31 x 128` bytes at offsets `128 + i * 128`): `name: [u8; 32]`, `start_lba: u64`, `sector_count: u64` (1 MiB / 2048-sector aligned), `byte_size: u64`, `flags: u32` (`CAT_FLAG_VALID = 1`, `CAT_FLAG_RO = 2`, `CAT_FLAG_PERSIST = 4`), `_pad: u32`, `fnv1a64: u64` (over exact `byte_size`).
  - Load decodes both A and B copies and selects the valid copy with highest `generation`; if neither exists, treats the catalog as empty without requiring reformat. Every commit writes the alternate A/B copy, flushes via `FLUSH CACHE EXT`, and verifies readback.
- **New `Hc::HostBlkIo` ops (dom0-only):**
  - `HOST_BLK_IMG_LIST = 11`: writes 2928-byte `ImgListResp` (`staged[16]` + `entries[31]` + pool/generation/slot/fallback telemetry) to `buf_gpa` (`rsi`); returns `0`.
  - `HOST_BLK_IMG_IMPORT = 12`: reads 80-byte `ImgOpReq` at `rsi` (optional 72-byte `ImgCatalogInfo` output at `rdx`), enforces `safe_ro == 0`, streams `stage:<name>` (or all staged modules when `IMG_OP_ALL` is set) in 128 KiB DMA chunks, flushes, readback-verifies FNV-1a64 over `byte_size`, and commits the alternate A/B catalog block.
  - `HOST_BLK_IMG_VERIFY = 13`: streams catalog image in 128 KiB chunks and verifies FNV-1a64 matches catalog (`-EFAULT` on mismatch).
  - `HOST_BLK_IMG_CLONE = 14`: on-disk 128 KiB chunked copy from `name` to `dst_name` (default `PERSIST` unless `IMG_OP_RO` set), flushes, readback-verifies FNV-1a64, and commits catalog.
  - `HOST_BLK_IMG_RM = 15`: requires `confirm_magic == HOST_BLK_IMG_RM_CONFIRM_MAGIC` (`0x4856_4F53_494D_4752`), clears `CAT_FLAG_VALID`, and commits catalog.
  - `HOST_BLK_IMG_BIND = 16`: binds, clears (`IMG_BIND_CLEAR`), or queries (`IMG_BIND_QUERY`) the kernel `HVOSCAT1` template-slot override for `gui0` (`IMG_BIND_SLOT_GUI0 = 0`) or `deb0` (`IMG_BIND_SLOT_DEB0 = 1`); optional `ImgCatalogInfo` written to `rdx`. Returns resolved sector count (`0` on clear).
  - `HOST_BLK_SLICES_SEED = 17`: requires `safe_ro == 0` and `confirm_magic == HOST_BLK_SLICES_SEED_CONFIRM_MAGIC` (`0x4856_4F53_534C_4943`); pre-validates ext4 superblock magic (`0xEF53` at offset `1024 + 56`) on `req.name` (CoW) and `req.dst_name` (`/home`) from `HVOSCAT1` (fallback `stage:`), streams strictly into `43000..47096` (4096 sectors) and `47096..55288` (8192 sectors), flushes via `FLUSH CACHE EXT`, and readback-verifies both ext4 superblocks and full FNV-1a64 digests.
- **Template slot `HVOSCAT1` fallback (`DISK_ATTACH_GUI_RO = 9`, `HOST_BLK_GUI_INFO = 7`):**
  - When no dedicated host PCI RO `gui0`/`deb0` drive is attached, `DISK_ATTACH_GUI_RO` (`arg = 0` for `gui0`, `arg = 1` for `deb0`, optional `r10 = 1` hint for `prefer_xfce`) resolves from `HVOSCAT1` (`img-bind` override -> `xfce`/`gui` for `gui0`, `trixie`/`debian` for `deb0`) and serves `VirtioBlkRo` reads directly from `[start_lba, start_lba + sector_count)` with zero RAM copy and RO write refusal.
  - `host-ahci-probe --slot-write/--slot-verify` uses non-overlapping diagnostic LBA `32` (clear of LBA `0` `HVOSAHCI`, LBAs `1..=16` `HVOSCAT1` A/B, LBAs `24..=25` RW probe scratch, LBAs `43000..55288` CoW/`/home`, and `CATALOG_POOL_START_LBA = 528384`).
- **New `Hc::DomSetDisk` op (dom0-only):**
  - `DISK_ATTACH_CATALOG_IMG = 28`: `rdi = dom_id`, `rdx = GPA of ImgOpReq` (`name`, `flags`: `IMG_OP_RW` requests writable binding on `PERSIST` entries, refused with `-EPERM` when entry is `RO` or host `safe_ro == 1`). Binds `VirtioBlk` (`/dev/vda`) directly to `[start_lba, start_lba + sector_count)` on the host disk with strict bounds enforcement, `VIRTIO_BLK_F_RO` + write rejection on RO windows, and zero RAM image copies. Returns `sector_count`.

## Batch 57: Bare-Metal PCI Ethernet Probe, Realtek `r8125` (`10ec:8125`) Driver & `HOST_NET_STATUS`

- **New `HwReport.nic_backend` code:** `HW_NIC_R8125 = 4` (keeps `HwReport` 128 bytes).
- **New `Hc::HostNetIo` op (`HOST_NET_STATUS = 3`, dom0-only / `CAP_NET_DRV`):**
  - Writes 248-byte `HostNetStatus` (`#[repr(C)]`, 8-byte aligned) to `buf_gpa` (`rsi`) and returns `0`. Always callable even when no supported host NIC is bound or link is down.
  - Fields: `backend: u8`, `present: u8`, `link_up: u8`, `pci_count: u8`, `vendor: u16`, `device: u16`, `bus: u8`, `dev: u8`, `func: u8`, `rev: u8`, `mac: [u8; 6]`, `speed_mbps: u16`, `_pad: u32`, `tx_packets: u64`, `rx_packets: u64`, `tx_errors: u64`, `rx_errors: u64`, `pci_devs: [HostNetPciDev; 8]` (24 B each: `bar: u64`, `vendor: u16`, `device: u16`, `bus: u8`, `dev: u8`, `func: u8`, `rev: u8`, `bar_idx: u8`, `bar_is_io: u8`, `_pad: [u8; 6]`).
- **Host NIC probe order & `dom0> net-status`:**
  - `host_net::init` scans all host PCIe ECAM buses (`min_bus..=max_bus`, fallback `0..=255` CF8) for every class `0x020000` Ethernet controller and logs `[net] pci BB:DD.F vid:did=VVVV:DDDD rev=0xRR bar=0x... (barN mmio|io)` (or `[net] pci: none`).
  - Driver binding order: Intel `e1000e` (`8086:10D3`/`100E`) -> Realtek `r8125` (`10ec:8125`, polling 64-entry RX/TX DMA rings on BAR2 MMIO, `IMR0_8125=0` + PCI `INTX_DISABLE`, `MISC.RXDV_GATED_EN` cleared) -> legacy `virtio-net-pci` (`1af4:1000`).
  - `HOST_NET_RX_FLUSH = 5` (`Hc::HostNetIo`, `dom0` or `CAP_NET_DRV`): discards stale buffered RX descriptors on the active host NIC, confirms `r8125` `ChipCmd.TE|RE` + `RxConfig` (`APM|AB`) + `MISC.!RXDV_GATED_EN` + `IDR0/IDR4` MAC remain armed, clears `ISR0_8125` `ROK|RER|RDU|FOVW` overflow latches, leaves software `rx_cur` aligned with the controller's live RX index, and returns the recycled descriptor count.
  - `dom0` checks both `present != 0` and live `link_up != 0` via `HOST_NET_STATUS`, preserving automatic `[NET: OFF]; local/offline mode` fallback whenever no supported NIC is present or the Ethernet link is down.
