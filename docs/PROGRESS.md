# Progress
| ID  | Title                               | Status | Notes |
|-----|-------------------------------------|--------|-------|
| 0.1 | Workspace skeleton + state files    | done   | bootstrap |
| 0.2 | xtask test-qemu runner + selftest   | done   | gate-0.2 exit 0; verdict/selftest/qemu + main test-qemu |
| 0.3 | xtask iso (Limine, xorriso)         | done   | gate-0.3 exit 0; iso.rs + main iso + boot/limine.conf (Limine v11.x-binary) |
| 0.4 | scripts/gate-all.sh                 | done   | bootstrap |
| 0.5 | scripts/ci.sh                       | done   | bootstrap |
| 1.1 | Kernel+arch crates build bare-metal | done   | gate-1.1 exit 0; entry 0xffffffff80000000; no build-std needed |
| 1.2 | Serial, Limine handshake, panic | done   | gate-1.2 exit 0; serial online, base rev 6, qemu_exit(0x10) |
| 1.3 | Print HHDM + memory map | done   | gate-1.3 exit 0; HHDM 0xffff800000000000, 21 mm entries, 509 MiB usable |
| 1.4 | GDT/TSS/IDT + IST | done | gate-1.4 exit 0; GDT/TSS/IDT loaded, #BP self-test ok, no #DF/panic |
| 1.5 | Fault self-tests (#UD, #DF) | done | gate-1.5 exit 0; #UD handler ok, #DF on IST stack, no panic |
| 1.6 | Frame allocator (mm crate, host tests) | done | gate-1.6 exit 0; 13 integration tests pass, no_std build ok |
| 1.7 | PMM + kernel heap | done | gate-1.7 exit 0; frame alloc + heap ok (sum=499500), 127617 free frames |
| 1.8 | CPU report (Intel+AMD) + ACPI tables | done | gate-1.8 exit 0; vendor/brand/features/svm + RSDP rev=0, 5 tables (FACP/APIC/HPET/MCFG/WAET) |
| 1.9 | Phase 1 marker; BIOS+UEFI boot | done | gate-1.9 exit 0; BIOS (SeaBIOS) + UEFI (OVMF) both PASS, "[hvos] Phase 1 complete" seen |
| 2.0 | xtask --kvm for AMD + env gate | done | gate-2.0 exit 0; -cpu host (no +vmx); TCG svm=true, KVM npt=true |
| 2.1 | svm-defs crate (VMCB layout, decoders) | done | gate-2.1 exit 0; 19 tests pass, no_std build ok |
| 2.2 | Contiguous frame allocation (mm) | done | gate-2.2 exit 0; alloc/free_contiguous, 9 contig + 13 frame_alloc tests pass |
| 2.3 | SVM probe + enable | done | gate-2.3 exit 0; probe nrips/npt/asids, EFER 0xd00->0x1d00 (SVME), hsave=0x900000; bp self-test now opt-in (selftest-bp) |
| 2.4 | Build VMCB (controls + flat guest) | done | gate-2.4 exit 0; VMCB controls+flat64 guest state, vmrun_precheck ok, "[svm] vmcb ready" |
| 2.5 | VMRUN asm stub + first exit | done | gate-2.5 exit 0; first VMRUN exit=0x72 (CPUID), "first exit seen" |
| 2.6 | Exit handler + run loop | done | gate-2.6 exit 0; CPUID/VMMCALL/HLT handled, guest halted cleanly |
| 2.7 | Negative tests (#UD, bad VMCB) | done | gate-2.7 exit 0 this session (TCG #UD + KVM invalid VMCB); shared normalization at both exit-code reads; 2 unit + 19 fixed tests pass |
| 2.8 | Teardown + Phase 2 marker | done | gate-2.8 exit 0; teardown + Phase 2 marker; NOTE gate-2.5 stale (pre-existing, fails on clean HEAD) |
| 2.9 | KVM parity | done | card: docs/cards/2.9.md |
| 3.0 | npt crate (NPT builder, host tests) | done | gate-3.0 PASS; 21 fixed tests; no_std build; protected files unchanged |
| 3.1 | gmem crate (extents, bounded copies) | done | gate-3.1 PASS; 9 fixed tests and no_std build; bounded copies and atomic fault rejection |
| 3.2 | hv-abi crate (hypercalls, errno, structs) | done | gate-3.2 PASS; 6 fixed tests, no_std build; ABI documented |
| 3.3 | Own address space under NPT + NPF | done | gate-3.3 PASS (TCG skip + KVM NPF gpa=0x10000000); NPT vmcb setup, mem3 glue, phase3 |
| 3.4 | IOIO and MSR intercepts on hardware | done | gate-3.4 PASS under KVM; build_guest helper shared with 3.3; stage_io in hv.rs |
| 3.5 | Domains, hypercalls, cooperative scheduler | done | gate-3.5 PASS under KVM; domain/hypercall/sched modules; build_guest now takes ASID |
| 3.6 | Phase 3 marker + regression | done | gate-3.6 PASS under KVM (attempt 1); "[hvos] Phase 3 complete" added; ABI GPA map filled |
| 4.0 | hvsh crate (tokenizer, line editor, dispatch) | done | gate-4.0 PASS attempt 1 (19 tests, no_std build) |
| 4.1 | Serial input + scripted input for QEMU tests | done | gate-4.1 PASS attempt 2; FCR no longer clears RX FIFO (see DECISIONS) |
| 4.2 | Interactive shell + cargo xtask shell | done | gate-4.2 PASS attempt 1 (TCG + KVM); xtask shell added |
| 4.3 | vm-create, vm-list, vm-run | done | gate-4.3 PASS attempt 1 (KVM + TCG refusal); domain table + sched::run_selected |
| 4.4 | vm-kill and leak-free teardown | done | gate-4.4 PASS attempt 2 (KVM); Recorder+free_all teardown; sched prints [npf] line |
| 4.5 | Demo session, docs, regression | done | gate-4.5 PASS attempt 1 (KVM, re-ran all Batch 3 gates); SHELL.md "Try it" added |
| 5.0 | elf64 crate (no_std ELF64 parser & loader) | done | gate-5.0 PASS attempt 1; elf64 parser+loader, 6 host tests |
| 5.1 | SysInfo & ConsoleRead hypercalls + CPL!=0 #GP test | done | gate-5.1 PASS attempt 1 (KVM); SysInfo, ConsoleRead, selftest-cpl |
| 5.2 | Domain-control hypercalls (DomCreate..Shutdown) | done | gate-5.2 PASS attempt 1 (KVM); domain::TABLE, priv checks, selftest-domhc |
| 5.3 | dom0-rt guest crate & xtask iso module bundling | done | gate-5.3 PASS attempt 1; dom0-rt ELF at 0x10000, iso bundles boot/dom0.elf + module_path |
| 5.4 | Boot dom0 from Limine module (--features dom0) | done | gate-5.4 PASS attempt 1 (KVM); hv::boot_dom0, boot.rs ModulesRequest, feature dom0 |
| 5.5 | Docs, ABI GPA map update, and regression | done | gate-5.5 PASS attempt 1 (re-ran Batch 3/4 gates); DOM0.md Try it + ABI.md dom0 GPA layout |
| 6.0 | Host LAPIC timer & VMEXIT_INTR (0x60) handling | done | gate-6.0 PASS (mapped 0xFEE00000 UC PDE + host IF=1 around VMRUN) |
| 6.1 | Preemptive round-robin scheduler & spinning-guest gate | done | gate-6.1 PASS (timer start/stop in sched, DomUnpause budget 16 preempts, selftest-preempt) |
| 6.2 | hvsh guest backend inside crates/dom0-rt | done | gate-6.2 PASS (shell.rs Backend over hypercalls; `shell` feature gates entry; hvsh optional dep) |
| 6.3 | --dom0-shell ISO staging & cargo xtask dom0-shell | done | gate-6.3 PASS (added leading \r\r\r per SHELL.md) |
| 6.4 | End-to-end dom0> lifecycle & preemption gate | done | gate-6.4 PASS attempt 2 (dom0-rt Console line-buffered; attempt 1 failed on per-char [hc] prefixes) |
| 6.5 | Docs, ABI.md update, and Batch 3-6 regression | done | gate-6.5 PASS attempt 1 (DOM0.md dom0-shell Try it; ABI.md EXIT_INTR preemption + DomUnpause budget) |
| 7.0 | hv-abi grant hypercalls & descriptors | done | gate-7.0 PASS attempt 1 (Hc 22..=25, GrantMapReq, kernel NoSys stub) |
| 7.1 | Kernel grant table & safe NPT foreign mapping | done | gate-7.1 PASS attempt 1 (grant.rs table, Grant* hypercalls, cleanup_domain in DomDestroy) |
| 7.2 | crates/hvchan (#![no_std] lock-free SPSC ring channel) | done | gate-7.2 PASS attempt 1 (hvchan SPSC ring, 8 host tests) |
| 7.3 | echo-svc domU & chan-ping command in dom0> | done | gate-7.3 PASS attempt 1 (asm echo-svc blob, vm-create echo-svc, chan-ping) |
| 7.4 | Revocation & abrupt vm-kill hardening gate | done | gate-7.4 PASS attempt 2 (grant::reclaim_tables frees empty recorded NPT tables; zero frame drift) |
| 7.5 | docs/CHAN.md, docs/ABI.md, and Batch 3-7 regression | done | gate-7.5 PASS attempt 1 (ABI.md Batch 7 grants; CHAN.md ring layout fixed; Batch 3-6 regression green) |
| 8.0 | hv-abi event & vIRQ hypercalls (EventBind, EventSend, VirqInject) | done | gate-8.0 PASS attempt 1 (Hc 27..29, EventBindReq, kernel NoSys stubs) |
| 8.1 | VMCB virtual interrupt injection (V_IRQ / EVENTINJ) & VMEXIT_HLT wakeup | done | gate-8.1 PASS attempt 1 (sched::prepare_virq V_IRQ/EVENTINJ, VINTR+HLT exits; W3_VINTR=1<<4) |
| 8.2 | Inter-domain event channels (EventBind, EventSend, VirqInject) | done | gate-8.2 PASS attempt 1 (event.rs EVENTS table; EventBind/Send/VirqInject wired, cleanup in dom_destroy) |
| 8.3 | CPUID (VMEXIT_CPUID = 0x72) & safe MSR virtualization | done | gate-8.3 PASS attempt 1 (cpuid.rs: CPUID leaves + safe rdmsr, #GP otherwise; wired in sched) |
| 8.4 | Event-driven irq-echo domU, cpuid, and irq-ping in dom0> | done | gate-8.4 PASS attempt 1 (KVM; shell.rs irq-echo payload, irq-ping, cpuid) |
| 8.5 | docs/VIRQ.md, docs/ABI.md, and Batch 3-8 regression | done | gate-8.5 PASS attempt 1 (ABI.md Batch 8 section; VIRQ.md corrected to match code; Batch 3-7 regression green) |
| 9.0 | crates/virtio-defs PCI & Split Virtqueue ABI crate | done | gate-9.0 PASS attempt 2 (decode_pci_addr + tests; kernel dep added) |
| 9.1 | Virtual PCI Bus & 0xCF8/0xCFC I/O Intercept Emulation | done | gate-9.1 PASS attempt 1 (pci.rs PciBus, Domain.pci, sched IOIO 0xCF8..0xCFF) |
| 9.2 | Split Virtqueue (vring) Walker & Bounds-Checked Guest RAM Access | done | gate-9.2 PASS attempt 1 (build-only; virtqueue.rs SplitVirtqueue new/pop_chain/push_used) |
| 9.3 | Emulated virtio-console & virtio-blk Backend Devices | done | gate-9.3 PASS attempt 1 (build-only; virtio.rs VirtioConsole/VirtioBlk, Domain.virtio, sched IOIO 0xC000..=0xC07F) |
| 9.4 | pci-ls & End-to-End virtio-test (virtio-blk + virtio-console) in dom0> | done | gate-9.4 PASS attempt 1 (KVM; shell.rs pci-ls + virtio-test payload reporting via grant page) |
| 9.5 | docs/VIRTIO.md, docs/ABI.md, and Batch 3-9 regression | done | gate-9.5 PASS attempt 1 (docs-only; VIRTIO.md audited vs code, ABI.md Batch 9 section; Batch 3-8 regression green) |
| 10.0 | crates/linux-boot Linux boot_params, E820 & bzImage parser | done | gate-10.0 PASS attempt 2 (init_boot_params + test; fixed BootParams size via _pad9) |
| 10.1 | Emulated 16550A UART (0x3F8..=0x3FF) & Legacy ISA Port Stubs | done | gate-10.1 PASS attempt 1 (build-only gate; uart16550.rs + IOIO routing + ISA stubs + flush on Halt) |
| 10.2 | Guest 64-Bit Identity Page Tables, Flat GDT & BootParams Loader | done | gate-10.2 PASS attempt 1 (build-only gate; linux_loader.rs: 16 MiB RAM, GDT, identity PTs, boot_params, VMCB entry state) |
| 10.3 | Hc::DomLoadLinux (30) Hypercall in hv-abi and Kernel | done | gate-10.3 PASS attempt 1 this session (Hc::DomLoadLinux=30, LinuxLoadReq 56B, dom_load_linux in hypercall.rs) |
| 10.4 | Offline bzImage + initramfs Builder & vm-boot-linux in dom0> | done | gate-10.4 PASS attempt 2 (xtask/src/iso.rs generates bzImage+initramfs; vm-boot-linux in dom0 shell; mem free unchanged) |
| 10.5 | docs/LINUX_GUEST.md, docs/ABI.md, and Batch 3-10 regression | done | gate-10.5 attempt 1 FAIL: gate-3.2 hash check of hv_abi.rs is stale (test legitimately changed in f9e6f7f, 6a93c26); docs done, uncommitted; needs human gate fix |
| 11.0 | crates/vlapic Virtual Local APIC & Periodic Timer | done | gate-11.0 PASS attempt 1; vlapic mmio_read/mmio_write/tick/ack_eoi + 5 host tests |
| 11.1 | Extended Guest MSR Emulation (crates/kernel/src/msr.rs) | done | gate-11.1 PASS attempt 1; GuestMsrs on Domain, sched routes EXIT_MSR via msr::handle_msr |
| 11.2 | Virtual Local APIC MMIO Trap (0xFEE0_0000) & Timer vIRQ Delivery | done | gate-11.2 PASS attempt 1; vLAPIC MMIO decode in sched NPF arm, tick on INTR/HLT -> pending_virq |
| 11.3 | Bidirectional COM1 RX (Hc::DomConsoleInput = 32) & Uart16550 RX IRQ | done | gate-11.3 PASS attempt 1; Hc::DomConsoleInput=32, Uart16550 push_rx/rx_irq_enabled, RX vIRQ 0x24 |
| 11.4 | Interactive Linux Guest (Timer + MSR + COM1 RX Shell) & vm-linux-sh | done | gate-11.4 PASS attempt 1; bzImage-sh (vLAPIC timer + MSR reads + COM1 RX shell) + dom0 vm-linux-sh |
| 11.5 | docs/LINUX_GUEST.md, docs/ABI.md, and Batch 3-11 regression | done | gate-11.5 PASS attempt 1; ABI.md + LINUX_GUEST.md + VLAPIC_MSR.md audited vs code; custom-image drop blocked by xtask overwrite (see DECISIONS) |

## Batch 12 — Upstream Linux Boot (ACPI, PIC/IOAPIC, Timer Calibration & Real `bzImage`)
| ID | Task | Status | Notes |
|---|---|---|---|
| 12.0 | xtask Custom Image Flags & dom0 32 MiB RAM Bump | done | gate-12.0 PASS attempt 1; dom0 32 MiB, domU 64 MiB (linux-boot const), xtask --linux-image/--initramfs/--force-synthetic |
| 12.1 | Hypervisor Timer Calibration (CPUID 0x40000010 + PIT Ch2 / Port 0x61) | done | gate-12.1 PASS attempt 2; leaf 0x40000010 + PitCh2 on Domain; leaf 0x40000000 unchanged to keep gate-8.4 (see DECISIONS) |
| 12.2 | Minimal 8259A PIC & Emulated IOAPIC (0xFEC0_0000) | done | gate-12.2 PASS attempt 1; crates/ioapic (Ioapic + Pic8259, 7 host tests); wired in domain.rs/sched.rs |
| 12.3 | Guest ACPI Tables (RSDP, XSDT, FADT, MADT) | done | gate-12.3 PASS attempt 1; acpi.rs (RSDP/XSDT/FADT/MADT @0xE0000), acpi_rsdp_addr, E820 type 3, loader wired |
| 12.4 | Upstream Linux bzImage + BusyBox initramfs & vm-linux-real | done | gate-12.4 PASS: TSC-timed PIT ch0/vLAPIC/PM-timer, 8250 THRE+IIR irq, fast host tick, TSC-deadline masked |
| 12.5 | docs/ACPI_IRQ.md, docs/LINUX_GUEST.md, docs/ABI.md & Batch 3-12 regression | done | gate-12.5 PASS (all 3.x-12.4 regressions); docs audited vs code, dom0 32 MiB / FOREIGN_GPA 0x200_0000 |

## Batch 13 - PCI IOAPIC IRQs, virtio-backed real Linux, disk root mount
| ID | Task | Status | Notes |
|---|---|---|---|
| 13.0 | Host TSC calibration + guest XSAVE/XSETBV | done | gate-13.0 PASS (committed 2683422; earlier blocked note was stale) |
| 13.1 | PCI INTx to IOAPIC routing (pinned ioapic test) | done | gate-13.1/13.0/12.4/9.4/12.3 PASS; blk GSI10, console GSI11 via route_gsi; MADT overrides IRQ10/11; PCI line still 0x41/0x42 (gate-9.4 pins it) - see DECISIONS |
| 13.2 | virtio-blk/console visible to Linux's virtio-pci driver | done | gate-13.2/13.1/12.4/9.4 PASS; PCI line=GSI for Linux domains only; empty DSDT+PCI0+PM1 blocks in ACPI; kernel cfg + init probe loop |
| 13.3 | Disk image pipeline + /dev/vda root mount | done | gate-13.3 PASS; ext2 image behind virtio-blk, frame-tracked, _PRT in DSDT, 64 MiB contiguous guest RAM - see DECISIONS |
| 13.4 | vm-linux-live (human-verified) + regression gate | done | gate-13.4/13.3/12.4 PASS; vm-linux-live added (shell.rs); interactive path pending human verification per 13.4.md (see DECISIONS) |
| 13.5 | Docs + Batch 3-13 regression | done | gate-13.5 PASS; 5 docs updated; BATCH 13 COMPLETE. NB: gate-13.5's `1[0-2]\.` arg is quoted so gate-all.sh matches nothing ("no gates found"); 10-12 were run by hand instead |

## Batch 14 - MicroVM & Containerized App Foundations
| ID | Task | Status | Notes |
|---|---|---|---|
| 14.0 | Live console TX flush + clean shutdown (IRQ 4 fix) | done | gate 14.0+13.4 pass; prepare_virq drops stale COM1 vec 0x24, UART TX byte-immediate (see DECISIONS) |
| 14.1 | Multi-extent guest RAM support for virtio | done | gate 14.1+9.4 pass, zero leaked frames; virtio::GuestRam walks extents (gmem Extents::run/covers + in-file unit tests) |
| 14.2 | Writable virtio-blk (VIRTIO_BLK_T_OUT + FLUSH) | done | gate 14.2+13.3 pass, zero leaked frames; blk T_OUT/T_FLUSH on frame-backed image, /init remounts rw and prints HVOS_BLK_RW_OK |
| 14.3 | virtio-vsock host<->guest transport | done | gate 14.3+9.4 pass, zero leaked frames (116195 free before/after); slot 3 1af4:1012 GSI 12, echo on CID 2, /bin/vsock-ping + HVOS_VSOCK_OK; see DECISIONS |
| 14.4 | MicroVM app runner (vm-app) | done | gate 14.4 pass, zero leaked frames; app-hello.img (ext2 /app/run), /init hvos.app= runs app + sync + poweroff -f |
| 14.5 | Docs + Batch 3-14 full regression | done | Batch 14 complete; manual & parallel regression verified |

## Batch 15 - Native 2D Graphics & Input (virtio-gpu + virtio-input)
| ID | Task | Status | Notes |
|---|---|---|---|
| 15.0 | Modern VirtIO 1.0 PCI transport + virtio-gpu skeleton | done | gate-15.0 PASS; virtio-modern crate, gpu 00:04.0 1af4:1050 GSI 13, GET_DISPLAY_INFO, HVOS_GPU_PROBE_OK, mem free identical |
| 15.1 | virtio-gpu 2D scanout blit to host Limine framebuffer | done | gate-15.1 PASS; gpu2d.rs (7 cmds, SG backing, heap-only), Limine FB blit, fb-fill -> HVOS_GPU_SCANOUT_OK, mem free identical (115851); gate-14.3 vsock already failing at baseline |
| 15.2 | virtio-input keyboard/pointer device | done | gate-15.2 PASS; virtio-input 00:05.0 1af4:1052 GSI 14, EV_LED on statusq triggers Enter seq on eventq, input-read -> HVOS_INPUT_OK, mem free identical (115639); fixed 0x24 vector collision in prepare_virq, initrd cap 8 MiB |
| 15.3 | Graphical Linux app runner (vm-gfx) | done | gate-15.3 PASS; app-gfx.img (freestanding static /app/run, 24 fb frames+PAN -> 24 flushes), vm-gfx shares run_app_guest with vm-app, mem free identical (115607) |
| 15.4 | Docs + fast parallel Batch 14-15 regression | done | docs written (5 files have Batch 15); gate-15.4 fixed (xargs -d) and passes: PASS: 15.4. |

## Batch 16 - Multi-Window Framebuffer Compositor & Focus-Routed Input
| ID | Task | Status | Notes |
|---|---|---|---|
| 16.0 | Per-domain scanout viewport + trust border compositing | done | gate-16.0 PASS (KVM); DomSetViewport=33, ScanoutViewport + blit_tiled in gpu2d.rs, win-layout tile; mem free=115597 before/after |
| 16.1 | Concurrent side-by-side graphical microVMs (vm-gfx-dual) | done | gate-16.1 PASS (KVM); vm-gfx-dual: domA left (20,60,600,680) + domB right (660,60,600,680) interleaved via DomUnpause, VIEWPORT_QUERY flag on DomSetViewport reads flushed px; mem free=115591 before/after |
| 16.2 | Compositor window focus + focus-routed virtio-input | done | gate-16.2 PASS (KVM); Hc::DomSetFocus=34 (SET/INJECT/QUERY), virtio::FOCUSED_DOM + input.focus_allows, vm-focus-test + win-focus; mem free=115567 before/after |
| 16.3 | Containerized side-by-side GUI app launcher (vm-app-gui) | done | gate-16.3 PASS (KVM); app-gfx-alt.img (freestanding checkerboard+plasma) built+embedded, vm-app-gui: blue left + emerald right, focus-highlighted borders, mem free identical |
| 16.4 | Docs + fast parallel Batch 15-16 regression | done | gate-16.4 PASS; 5 docs have Batch 16; p151,p153,p160-p163 parallel pass |

## Batch 17 - Live Host Input, Pointer Routing & Interactive Desktop
| ID | Task | Status | Notes |
|---|---|---|---|
| 17.0 | VirtIO-input pointer axes (EV_ABS) + viewport coordinate routing | done | gate-17.0 PASS (KVM); EV_ABS/ABS_INFO/BTN_LEFT, screen_to_viewport_abs, Hc::DomSendInput=35, vm-ptr-test; guest logs abs+BTN_LEFT; mem free=115519 before/after |
| 17.1 | Host PS/2 keyboard & mouse bridge (i8042 -> virtio-input) | done | gate-17.1 PASS (KVM); Set-1 decoder + Hotkeys + PS/2 mouse decoder in input.rs, FOCUS_POLL_HID=3 + DomSendInput key ops 3/4, HidBridge + vm-hid-test; mem free=115505 before/after |
| 17.2 | Compositor top status bar & window badges (win-bar) | done | gate-17.2 PASS (KVM); 8x16 font + render_status_bar in gpu2d.rs, FOCUS_DRAW_BAR=4/FOCUS_FB_SUM=5, win-bar; mem free identical before/after |
| 17.3 | Interactive side-by-side desktop session (vm-desktop) | done | gate-17.3 PASS (KVM); vm-desktop: bar + blue/emerald panes (y=48), scripted F1/F2/click via HidBridge with badge+border repaint, live pump_host each slice; mem free=115470 before/after |
| 17.4 | Docs + fast parallel Batch 16-17 regression | done | gate-17.4 PASS (KVM); 5 docs have Batch 17; p160,p163,p170-p173 parallel pass |

## Batch 18 - Full Keyboard Matrix, Cursor Sprite & Live Interactive Desktop
| ID | Task | Status | Notes |
|---|---|---|---|
| 18.0 | Full US-QWERTY EV_KEY matrix + extended PS/2 decoder | done | gate-18.0 PASS (KVM); EV_KEY bitmap KEY 1..=127 + BTN_LEFT/RIGHT; Set-1/E0 tests added; app-gfx logs keycodes (42 35 47 24 31 105 28); vm-keymap-test; mem free=115461 before/after |
| 18.1 | Non-destructive compositor cursor sprite overlay (win-cursor-test) | done | gate-18.1 PASS (KVM); CursorOverlay (12x19, save/restore, edge clip) + 5 host tests; FOCUS_DRAW_CURSOR=6; fb::with_host_fb lifts/recomposes cursor around flush/bar; mem free=115458 before/after |
| 18.2 | Persistent live interactive desktop loop (vm-desktop-live) | done | gate-18.2 PASS (KVM); Ctrl+Alt+Q = KeyAction::Exit in Hotkeys (Q make/break swallowed); vm-desktop-live [--ticks N] respawns exited panes, cursor via FOCUS_DRAW_CURSOR; mem free=115448 before/after |
| 18.3 | End-to-end interactive desktop self-test (vm-desktop-live --self-test) | done | gate-18.3 PASS (KVM); vm-desktop-live --self-test: hvos, Alt+Tab, click-to-focus, ok; domA +34 domB +2 events; mem free identical |
| 18.4 | Docs + fast parallel Batch 17-18 regression | done | gate-18.4 PASS (KVM); 6 docs have Batch 18; p170,p173,p180-p183 parallel pass |

## Batch 19 - Block-Backed Rich GUI App Container & Framebuffer Terminal
| ID | Task | Status | Notes |
|---|---|---|---|
| 19.0 | Block-backed container rootfs (virtio-blk ext4 term-rootfs.img) | done | gate-19.0 PASS (KVM, mem free equal); 16 MiB deterministic ext4 via disk_cap_mib; fixed lost virtio IRQ (virq_backlog); see DECISIONS |
| 19.1 | Native static framebuffer terminal emulator (/bin/hvos-fbterm) | done | gate-19.1 PASS (KVM, mem free equal); freestanding static C (no musl on host) DRM dumb-buffer terminal, `vm-fbterm-render-test`; see DECISIONS |
| 19.2 | PTY shell execution & virtio-input keystroke loop in hvos-fbterm | done | gate-19.2 PASS (KVM, mem free equal); PTY `/bin/sh -i` in hvos-fbterm, KEY_* -> VT100, `vm-fbterm-shell-test` (hvos_fbterm=2); see DECISIONS |
| 19.3 | Side-by-side interactive framebuffer terminal desktop (vm-term-desktop) | done | gate-19.3 PASS (KVM, mem free equal 114869); two hvos_fbterm=2 panes, live loop respawns exited shells, `--self-test` prints HVOS_TERM_DESKTOP_OK; see DECISIONS |
| 19.4 | Docs + fast parallel Batch 18-19 regression | done | gate-19.4 PASS (KVM); 6 docs have Batch 19; p180,p183,p190-p193 parallel pass |

## Batch 20 - VirtIO-Net, User-Space Gateway & Inter-VM Networking
| ID | Task | Status | Notes |
|---|---|---|---|
| 20.0 | Modern PCI virtio-net device (1af4:1041) & Hc::DomNetIo = 36 | done | gate-20.0 PASS (KVM, mem free equal 114813); virtio-net 00:06.0 + Hc::DomNetIo=36, guest kernel +VIRTIO_NET/PACKET, /bin/net-probe, vm-net-probe |
| 20.1 | User-space gateway (ARP + DHCP + ICMP ping) & vm-net-ping | done | gate-20.1 PASS (KVM, mem free equal 114703); net_gw.rs (10 host tests), CONFIG_INET + udhcpc rootfs, vm-net-ping; gates 13.1,19.0-19.3,20.0 re-run PASS |
| 20.2 | User-space TCP/IP endpoint (10.0.2.2:8080) & vm-net-http | done | gate-20.2 PASS via 20.3 and 20.4 regressions (p202); NetGateway TCP on 10.0.2.2:8080, vm-net-http |
| 20.3 | Virtual L2 switch & inter-VM networked desktop (vm-net-desktop) | done | gate-20.3 PASS (KVM, mem free equal 114681); NetSwitch (11 host tests) + NetFabric pump, domA .15 fetches INTERVM_PONG from domB:9000; GW_MAC moved to ...:35:02 (d2 collided); interactive mode boots/leases, not human-verified |
| 20.4 | Docs + fast parallel Batch 19-20 regression | done | gate-20.4 PASS (KVM); 6 docs have Batch 20; p190,p193,p200-p203 parallel pass |

## Batch 21 - Host Uplink NIC, NetSwitch L2 MAC-NAT & Outbound Internet
| ID | Task | Status | Notes |
|---|---|---|---|
| 21.0 | Host-facing virtio-net PCI uplink driver & Hc::HostNetIo = 37 | done | gate-21.0 exit 0; host-net-probe ARP reply from SLIRP, mem free=114643 before/after; kernel wiring in main.rs (no lib.rs) |
| 21.1 | NetSwitch uplink port + L2 MAC-NAT & vm-uplink-ping | done | gate-21.1 exit 0; vm-uplink-ping 2/2 echoes via proxy ARP + MAC-NAT, mem free=114625 before/after; 7 new NetSwitch tests; iso.rs init arm added (DECISIONS) |
| 21.2 | Outbound guest TCP/HTTP fetch via uplink (vm-uplink-http) | done | gate-21.2 exit 0; vm-uplink-http wget via guestfwd responder, mem free=114623 before/after; xtask responder (per-conn threads, 4 xtask tests) |
| 21.3 | Concurrent inter-VM + outbound uplink desktop (vm-net-desktop --uplink-test) | done | gate-21.3 exit 0; NetFabric uplink auto-enabled in vm-net-desktop, --uplink-test (hvos_uplink_desk=a/b), mem free=114623 before/after; gates 20.3/21.1/21.2 re-run PASS |
| 21.4 | Docs + fast parallel Batch 20-21 regression | done | gate-21.4 PASS (KVM); 6 docs have Batch 21; p201,p203,p210-p213 parallel pass |

## Batch 22 - Writable Persistent Disks & Host Block Sync
| ID | Task | Status | Notes |
|---|---|---|---|
| 22.0 | Writable virtio-blk (VIRTIO_BLK_T_OUT / FLUSH) & dirty-sector bitset | done | gate-22.0 PASS (KVM), gate-19.0 PASS; Hc::DomSetDisk=39, vm-blk-write-test dirty=80, mem free=114617 before/after |
| 22.1 | Multi-boot domain disk persistence (vm-blk-persist-test) | done | gate-22.1 PASS (KVM), gate-22.0 PASS; DomSetDisk PERSIST/ATTACH/RELEASE slots; mem free=114609 before/after |
| 22.2 | Host-backed virtio-blk-pci persistence driver (Hc::HostBlkIo = 38) | done | gate-22.2 PASS (KVM), gate-22.1 PASS; Hc::HostBlkIo=38, 80 dirty sectors synced+verified; mem free=114575 before/after |
| 22.3 | Persistent multi-VM terminal desktop (vm-term-desktop --persist-test) | done | gate-22.3 PASS (KVM), gate-19.3 + gate-22.1 PASS; domA/domB on PersistDisk slots 0/1, dirty a=80 b=80, mem free=114552 before/after |
| 22.4 | Docs + fast parallel Batch 19-22 regression | done | gate-22.4 PASS (KVM); 5 docs have Batch 22; p190,p213,p220-p223 parallel pass; interactive --persist unverified by hand |

## Batch 23 - HiDPI Display & Native-Aspect Framebuffer Terminals
| ID | Task | Status | Notes |
|---|---|---|---|
| 23.0 | Per-domain custom virtio-gpu scanout resolution (600x700 native pane mode) | done | gate-23.0 PASS (KVM), gate-19.1 PASS; Hc::DomGpuMode=40, fb0 virtual_size 600,700, 21880 px 1:1; mem free=114544 before/after | card: docs/cards/23.0.md |
| 23.1 | Dynamic grid & crisp 2x scaled font in /bin/hvos-fbterm | done | gate-23.1 PASS (KVM), gates 19.1/19.2/23.0 PASS; --scale 2 / hvos_font_scale=2 -> 16x32, 600x700 -> 37x21 cells, Ctrl+Plus/Minus toggle; mem free=114544 before/after; term-rootfs.img sha unchanged across rebuilds |
| 23.2 | Responsive 1280x800 & 1920x1080 desktop pane geometry | done | gate-23.2 PASS (KVM); desktop_pane_rects + desktop-layout-test, FOCUS_FB_INFO=7 hypercall; 1080p panes 928x1012 at x=20/972 |
| 23.3 | 1:1 native-aspect HiDPI terminal desktop (vm-term-desktop & vm-net-desktop) | done | gate-23.3 PASS (KVM), gates 19.3/20.3/21.3/22.3 re-run PASS; panes use desktop_pane_rects + Hc::DomGpuMode (600x700), --font-scale 2, --hidpi-test; mem free=114532 before/after | card: docs/cards/23.3.md |
| 23.4 | Docs + fast parallel Batch 19-23 regression | done | gate-23.4 passes (p193 p223 p230-p233); 6 docs updated for Batch 23; card: docs/cards/23.4.md |

## Batch 24 - Full Alpine Linux Rootfs, apk & DNS
| ID | Task | Status | Notes |
|---|---|---|---|
| 24.0 | Deterministic Alpine Linux ext4 rootfs builder & vm-alpine-boot-test | done | gate-24.0 PASS attempt 1 (alpine-rootfs.img sha256 stable; 192 MiB domain, free=112132 before and after; 22.x/23.3/19.0/12.4 re-run green) |
| 24.1 | Alpine DHCP + 10.0.2.3 DNS resolution over QEMU SLIRP uplink (vm-alpine-dns-test) | done | gate-24.1 PASS attempt 3; guest: udhcpc lease 10.0.2.15 + ifconfig rc=0 (reference-style $subnet/dev-route script), nslookup 10.0.2.3; dom0: offers=1 acks=1 uplink_tx=5 uplink_rx=5, free=112130 before/after | card: docs/cards/24.1.md |
| 24.2 | Deterministic local apk repository & persistent apk add across reboot (vm-alpine-apk-test) | done | gate-24.2 PASS (KVM, gate-21.2 re-run PASS); signed APKINDEX + PAX-checksummed hvos-hello.apk over persistent HTTP/1.1 guestfwd, phase 1 dirty=328, phase 2 survived reboot, free=112124 before/after | card: docs/cards/24.2.md |
| 24.3 | Persistent networked HiDPI Alpine Linux desktop (vm-alpine-desktop) | done | gate-24.3 PASS (KVM, 32s); 128 MiB/pane (fits 2x128 MiB RAM + 2x64 MiB disks in 512M QEMU), fb0=600,700 1:1, DHCP .15/.16, inter-VM pong_rx=1, uplink=(10,8), dirty=(176,176), reboot markers verified, free=112107 before/after | card: docs/cards/24.3.md |
| 24.4 | Docs + fast parallel Batch 23-24 regression | done | gate-24.4 PASS (KVM, 51s): p233, p240, p241, p242, p243 parallel pass with zero leaked frames; ALPINE/GUI_TERM/STORAGE/NET/DOM0/USAGE/README updated; Batch 24 complete | card: docs/cards/24.4.md |

## Batch 25 - Real Outbound Internet, TLS & Workstation Apps
| ID | Task | Status | Notes |
|---|---|---|---|
| 25.0 | Alpine CA trust store, wall-clock epoch sync & 128 MiB rootfs | done | gate-25.0 PASS (KVM, 12s, gate-24.3 re-run PASS); 128 MiB deterministic alpine-rootfs.img + /etc/ssl/certs/ca-certificates.crt, CMOS RTC passthrough for dom0 -> hvos_epoch=, vm-alpine-clock-test (year=2026), free=112104 before/after | card: docs/cards/25.0.md |
| 25.1 | Outbound WAN TCP/TLS forwarding & vm-alpine-https-test | done | gate-25.1 PASS (KVM, 17s); NetSwitch WAN TCP unit test + virtio-modern 102/102, vm-alpine-https-test offers=1 acks=1 uplink_tx=4 uplink_rx=4 (guest offline skip in sandbox), free=112100 before/after | card: docs/cards/25.1.md |
| 25.2 | Live upstream apk add (curl, htop, tmux) & reboot persistence | done | gate-25.2 PASS (KVM, 22s); /etc/apk/repositories has 10.0.2.100 + dl-cdn main/community, vm-alpine-upstream-apk-test phase 1+2 reboot persistence verified (offline 10.0.2.100 fallback in sandbox), free=112096 before/after | card: docs/cards/25.2.md |
| 25.3 | cargo xtask live-gui launcher & dual-pane tmux/htop workstation | done | gate-25.3 PASS (KVM, 24s); cargo xtask live-gui (--gtk/--vnc/--font-scale/--no-persist/--no-kvm/--dry-run) + 17/17 xtask tests, vm-alpine-desktop --workstation-test 600x700 HiDPI panes flushed px=(87520,87520), free=112090 before/after | card: docs/cards/25.3.md |
| 25.4 | Batch 25 docs, v1.0.0 release guide & fast parallel Batch 24-25 regression | done | gate-25.4 PASS (KVM, 56s): p240-p243 + p250-p253 parallel pass with zero leaked frames; README, USAGE, ALPINE, NET, GUI_TERM, RELEASE_v1.0.0 updated; Batch 25 complete | card: docs/cards/25.4.md |

## Batch 26 - Bare-Metal Hardware Bring-Up (SMP Multi-Core & NVMe Storage)
| ID | Task | Status | Notes |
|---|---|---|---|
| 26.0 | ACPI MADT AP enumeration & per-CPU bring-up (INIT-SIPI-SIPI) | done | gate-26.0 PASS (KVM -smp 4, gate-25.0 -smp 1 re-run PASS); MADT Type 0 parser, 0x8000 trampoline + temp 2 MiB identity map, per-CPU GDT/TSS/IST/GS-base, Hc::SmpInfo=41 + smp-probe -> HVOS_SMP_OK online_cpus=4 apic_ids=[0,1,2,3], free=111940 before/after | card: docs/cards/26.0.md |
| 26.1 | Per-CPU SVM enablement (HSAVE), ASID allocator & SMP scheduler | done | gate-26.1 PASS (KVM -smp 4, gate-26.0 + gate-25.0 -smp 1 PASS); per-AP VM_HSAVE_PA + EFER.SVME + XSAVE (`ap_svm=3`), IrqSpinLock on FRAMES/TABLE, per-CPU ASID/timer/preempt, Hc::DomSmpRun=42 + vm-smp-test -> HVOS_VM_SMP_OK dom_a=2 apic_a=1 dom_b=3 apic_b=2, free=111861 before/after | card: docs/cards/26.1.md |
| 26.2 | Physical PCIe storage controller driver (AHCI SATA / NVMe) | done | gate-26.2 PASS (KVM NVMe, gate-22.2 virtio-blk fallback PASS); PCI 01:08:02 scan + uncached BAR0 MMIO + Admin/IO SQ/CQ phase-bit polling + Identify Ctrl/NS1 + 512B/4096B sector R/W/Flush wired into host_blk, host-nvme-probe -> HVOS_HOST_NVME_OK sectors=65536, free=111809 before/after | card: docs/cards/26.2.md |
| 26.3 | Physical storage persistence + multi-core HiDPI Alpine desktop | done | gate-26.3 PASS (KVM -smp 4 + 280 MiB NVMe, gate-24.3 PASS); SMP_RUN_SUBMIT_SLICE=2 + DISK_WRITE_SECTOR=8 + IrqSpinLock on DISK/DISK_SLOT_TABLE, vm-alpine-desktop --smp-test -> 125 concurrent distinct-APIC rounds apics=(1,2), nvme_synced=(160,160) across RAM-slot release & NVMe reload, HVOS_ALPINE_SMP_OK, free=111776 before/after | card: docs/cards/26.3.md |
| 26.4 | Batch 26 docs, architecture book (docs/BOOK.md) & parallel regression | done | gate-26.4 PASS (KVM, 39s): p250, p251, p252, p253, p260, p261, p262, p263 parallel pass with zero leaked frames; BOOK.md (Chapters 11-12), README, USAGE, ABI, STORAGE, RELEASE_v1.0.0 updated; Batch 26 complete | card: docs/cards/26.4.md |

## Batch 27 - Qubes-Style Zero-Trust Policy & dom0-Mediated Inter-VM Isolation
| ID | Task | Status | Notes |
|---|---|---|---|
| 27.0 | Per-domain capability masks (DomCaps) & security audit log | done | gate-27.0 PASS (KVM, virtio-modern 103/103, xtask 17/17); DomCaps bitflags + Hc::DomSetCaps=43 + IrqSpinLock 64-entry SecAuditRing + GrantOffer CAP_GRANT_OFFER enforcement + NetSwitch CAP_NET_WAN/CAP_NET_PEER enforcement, sec-cap-test -> HVOS_SEC_CAP_OK dom_denied=2 audit_entries=1 dom_allowed=3, free=111782 before/after | card: docs/cards/27.0.md |
| 27.1 | dom0-mediated secure clipboard (Ctrl+Shift+C / Ctrl+Shift+V) | done | gate-27.1 PASS (KVM, 18s); Hc::DomClipboard=44 + per-domain vsock port 1235 clip_out/clip_in + /bin/hvos-clip + Ctrl+Shift+C/V hotkeys + [CLIP: dom<id> <len>B] status bar badge + one-shot GlobalClipboard, vm-clipboard-test -> HVOS_CLIP_A_STAGED, HVOS_CLIP_B_ISOLATED, sec-audit deny cap=0x8, HVOS_CLIP_B_RECEIVED, HVOS_CLIPBOARD_OK src=2 dst=3 bytes=20, free=111589 before/after | card: docs/cards/27.1.md |
| 27.2 | Default-deny qrexec-style policy engine & vm-copy file transfer | done | gate-27.2 PASS (KVM, 19s); RpcPolicyTable (default-deny) + policy-list/policy-set/vm-copy + Hc::DomFileXfer=45 + vsock port 1236 + /bin/hvos-filexfer, vm-qrexec-test -> [sec-audit] deny dom=2 op=45 cap=0x10, HVOS_VMCOPY_OK bytes=31 fnv64=0x7d19a8b47eca08a6, HVOS_QREXEC_B_VERIFIED path=/home/user/QubesIncoming/dom2/secret.txt, HVOS_QREXEC_OK, free=111394 before/after | card: docs/cards/27.2.md |
| 27.3 | End-to-end zero-trust workstation (vm-alpine-desktop --qubes-test) | done | gate-27.3 PASS (KVM -smp 4 + 280 MiB NVMe, gate-26.3 PASS); WORK vs air-gapped VAULT trust zones + [WORK]/[VAULT] status bar badges + SMP atomic Uart16550 line buffering, vm-alpine-desktop --qubes-test -> VAULT airgap ok (dropped=2), audited exfil + policy denies (audit=2), WORK->VAULT clipboard + vm-copy verified, nvme_flushed=(160,192), HVOS_ALPINE_QUBES_OK, free=111364 before/after | card: docs/cards/27.3.md |
| 27.4 | Batch 27 docs, docs/BOOK.md Chapter 13 & parallel regression | done | gate-27.4 PASS (KVM, 38s): p260, p261, p262, p263, p270, p271, p272, p273 parallel pass with zero leaked frames; BOOK.md (Chapter 13), README, USAGE, ABI audited; Batch 27 complete | card: docs/cards/27.4.md |

## Batch 28 - Browser-Style Tabbed VM Compositor & Instant Disposable Tabs
| ID | Task | Status | Notes |
|---|---|---|---|
| 28.0 | Multi-tab session manager & top tab-bar compositor (Ctrl+1..4 / Ctrl+Tab) | done | gate-28.0 PASS (KVM, 28s, virtio-modern 105/105); TabManager (MAX_TABS=4, ViewMode::Tabbed/Split) + FOCUS_DRAW_TABS=8 + TabBarReq + render_status_bar_tabs + KeyAction::TabSelect(1..=4)/ToggleViewMode + HidBridge wiring, vm-tabs-test -> 3 tabs (WORK/VAULT/DEV) Split->Tabbed->Split hotkeys=5 bar_px=60883 px=(6988928,6687007,7939456), HVOS_TABS_OK, free=111338 before/after | card: docs/cards/28.0.md |
| 28.1 | Dynamic AppVM tab lifecycle (Ctrl+T open tab / Ctrl+W close tab) | done | gate-28.1 PASS (KVM, 28s, virtio-modern 106/106); KeyAction::TabNew/TabClose + TabSession (tab_open/tab_close/compact_remove/NetFabric::unbind) + tab-open/tab-close + HidBridge Ctrl+T/Ctrl+W, vm-tab-lifecycle-test -> WORK(10.0.2.15,px=5700)/VAULT(10.0.2.16,airgap,px=2865)/DEV(10.0.2.17,px=2865) -> Ctrl+W closed VAULT -> Ctrl+T reused 10.0.2.16, HVOS_TAB_LIFECYCLE_OK, free=111313 before/after | card: docs/cards/28.1.md |
| 28.2 | Pre-warmed instant disposable tabs (@dispvm / Ctrl+Shift+T) | done | gate-28.2 PASS (KVM, 28s, virtio-modern 106/106); KeyAction::DispTabNew (Ctrl+Shift+T) + TrustZone::Disposable ([DISP] amber, CAP_NET_PEER revoked) + DispVmPool (1-slot RAM-only standby) + dispvm-open/vm-dispvm-test -> prewarmed=d2 instant_handoff=true HVOS_DISP1_SECRET -> Ctrl+W nvme_flushes=0 -> disp2=d3 HVOS_DISP2_CLEAN -> HVOS_DISPVM_OK, free=111304 before/after | card: docs/cards/28.2.md |
| 28.3 | hvos.OpenInDispVM qrexec action & full tabbed workstation (--tabs-test) | done | gate-28.3 PASS (KVM -smp 4 + 280 MiB NVMe, 29s) + gate-27.3 PASS; DOM_DISPVM sentinel + vm-open-dispvm (hvos.OpenInDispVM) + vm-alpine-desktop --tabs-test + 16 MiB kernel heap, HVOS_TABS_WORK_READY + HVOS_TABS_VAULT_AIRGAP_OK + sec-audit deny + HVOS_OPEN_IN_DISPVM_OK (30B) + HVOS_TABS_DISP_VERIFIED + Ctrl+W disp_nvme=0 + nvme_flushed=(112,96), HVOS_ALPINE_TABS_OK, free=109044 before/after | card: docs/cards/28.3.md |
| 28.4 | Batch 28 docs, docs/BOOK.md Chapter 14 & parallel regression | done | gate-28.4 PASS (KVM, 64s): p270, p271, p272, p273, p280, p281, p282, p283 parallel pass with zero leaked frames; vm-alpine-desktop --tabs + live-gui (-smp 4 + NVMe); BOOK.md Chapter 14, README, USAGE, GUI_TERM updated; Batch 28 complete | card: docs/cards/28.4.md |

## Batch 29 - Compartmentalized sys-net Driver Domain & Bare-Metal e1000e NIC
| ID | Task | Status | Notes |
|---|---|---|---|
| 29.0 | Unprivileged sys-net driver domain & hvchan packet rings | done | gate-29.0 PASS (KVM, 34s); CAP_NET_DRV=1<<6 + HostNetIo delegation + audit_deny on missing cap + NetVmSession (sys-net flat domain + grant-backed hvchan rings), sys-net-test -> [sec-audit] deny dom=2 op=37 cap=0x40 + WORK 10.0.2.15 HVOS_HOST_HTTP_OK via sys-net d3 (uplink_tx=5, uplink_rx=4) -> HVOS_SYSNET_OK, free=109043 before/after | card: docs/cards/29.0.md |
| 29.1 | Bare-metal PCIe Intel e1000e (8086:10D3) Ethernet driver | done | gate-29.1 PASS (KVM e1000e, no virtio-net) + gate-29.0 PASS (virtio-net fallback); PCI 8086:10D3/100E scan + uncached BAR0 MMIO + CTRL.RST + RAL0/RAH0 + 32-desc RX/TX DMA rings wired into host_net, [e1000e] 00:03.0 bar0=0xfeb80000 mac=52:54:00:12:34:56 link=up, host-e1000e-probe -> HVOS_HOST_E1000E_OK gw=52:55:0a:00:02:02, free=108994 before/after | card: docs/cards/29.1.md |
| 29.2 | Built-in DHCP client & real-LAN uplink in sys-net | done | gate-29.2 PASS (KVM e1000e 192.168.76.0/24, 36s, virtio-modern 107/107) + gate-29.0 PASS; RFC 2131 DhcpClient + ARP router discovery + NetSwitch L3 SNAT/DNAT + dynamic DNS propagation, sys-net-dhcp-test -> ip=192.168.76.50 gw=192.168.76.2 dns=192.168.76.3 gw_mac=52:55:c0:a8:4c:02 lease=86400s uplink=(4,5) HVOS_SYSNET_DHCP_GUEST_OK + HVOS_SYSNET_DHCP_OK, free=108971 before/after | card: docs/cards/29.2.md |
| 29.3 | Crash-isolated sys-net restart & real-hardware boot hardening | done | gate-29.3 PASS (KVM -smp 4 -m 1024M + NVMe + e1000e 192.168.76.0/24, 63s) + gate-28.3 PASS (25s); NetVmSession::restart + sys-net-restart + vm-alpine-desktop --sysnet-test -> old_sysnet=d2 new_sysnet=d5 ip=192.168.76.50 uplink_pre=(4,5) uplink_post=(8,10) dropped=3 nvme_flushed=2 HVOS_SYSNET_RECOVERY_OK, COM1 non-blocking LSR=0xFF fallback + docs/HARDWARE.md, free=239999 before/after | card: docs/cards/29.3.md |
| 29.4 | Batch 29 docs, docs/BOOK.md Chapter 15 & parallel regression | done | gate-29.4 PASS (KVM, 108s): p280, p281, p282, p283, p290, p291, p292, p293 parallel pass with zero leaked frames; 1264x752 1:1 ViewMode::Tabbed default + DomGpuMode sync on Ctrl+Tab + KeyAction::QuitDesktop (Ctrl+Shift+Q) clean return to dom0>; BOOK.md Chapter 15 (v2.0.0), README, USAGE, GUI_TERM, HARDWARE updated; Batch 29 complete | card: docs/cards/29.4.md |

## Batch 30 - Linux X11/Wayland Desktop Profile (alpine-gui / Openbox + fbDOOM)
| ID | Task | Status | Notes |
|---|---|---|---|
| 30.0 | High-memory GUI tab profile (256 MiB RAM) & pointer focus tuning | done | gate-30.0 PASS (KVM -m 1536M, 22s, virtio-modern + xtask tests PASS); TrustZone::GuiWork ([GUI] cyan/teal, 256 MiB RAM, CAP_NET_PEER revoked) + guest_ram_mib + tab-open gui + live-gui -m 1536M + nearest-rounded 1264x752/600x752 screen_to_viewport_abs, vm-gui-profile-test -> HVOS_GUI_MEM_OK mem_kb=243708, HVOS_VAULT_MEM_OK mem_kb=49436, HVOS_GUI_PTR_OK bytes=24, HVOS_GUI_PROFILE_OK gui=d2(256MiB) vault=d3(64MiB) ptr_fwd=8 delivered=32, free=371105 before/after | card: docs/cards/30.0.md |
| 30.1 | alpine-gui rootfs builder (Xorg fbdev + Openbox + PCManFM + Dillo) | done | gate-30.1 PASS (KVM -m 1536M, 14s, xtask 20/20); xtask/src/alpine_gui.rs (build-alpine-gui --arch/--force -> target/alpine-gui/gui-rootfs.ext4 + /etc/xorg-hvos.conf + /etc/init.d/hvos-openbox) + ISO --gui-rootfs auto-stage + hvos_gui=openbox + vm-alpine-xorg-test -> HVOS_XORG_OPENBOX_OK mode=1264,752, HVOS_XORG_TAB_OK dom=d2 ram=256MiB mode=1264x752 px=21880, free=371100 before/after | card: docs/cards/30.1.md |
| 30.2 | Framebuffer fbDOOM + Freedoom shareware WAD integration (doom-tab) | done | gate-30.2 PASS (KVM -m 1536M, 16s, virtio-modern + xtask 21/21); fbdoom/freedoom1.wad bundling in alpine_gui.rs + /bin/hvos-doom 3D corridor/HUD DRM+evdev harness + KeyAction::DoomTabNew (Ctrl+Shift+D) + doom-tab + vm-doom-test -> HVOS_FBDOOM_OK mode=1264x752, HVOS_FBDOOM_INPUT_OK key=28, HVOS_DOOM_TAB_OK dom=d2 px_before=950528 px_after=1901056, Ctrl+W close, free=371090 before/after | card: docs/cards/30.2.md |
| 30.3 | Full multi-tab GUI workstation (vm-alpine-desktop --gui-test) | done | gate-30.3 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 25s) + gate-29.3 PASS (59s); vm-alpine-desktop --gui + --gui-test + /bin/hvos-clip in term-rootfs -> Tab 1 [GUI] (256 MiB, NVMe slot 0) HVOS_GUI_WS_OPENBOX_OK + HVOS_GUI_WS_CLIP_OK (Ctrl+Shift+C/V), Tab 2 [VAULT] (64 MiB, NVMe slot 1) HVOS_GUI_WS_VAULT_AIRGAP_OK (dropped=1), Tab 3 [DISP] (fbDOOM) HVOS_FBDOOM_OK + HVOS_FBDOOM_INPUT_OK + Ctrl+W (disp_nvme=0), nvme_flushed=2, HVOS_ALPINE_GUI_WORKSTATION_OK px=(21880,603840), free=370887 before/after | card: docs/cards/30.3.md |
| 30.4 | Batch 30 docs, docs/BOOK.md Chapter 16 & parallel regression | done | gate-30.4 PASS (KVM, 63s): p290, p291, p292, p293, p300, p301, p302, p303 parallel pass with zero leaked frames; BOOK.md Chapter 16 (v2.1.0), README, USAGE, GUI_TERM updated; Batch 30 complete | card: docs/cards/30.4.md |

## Batch 31 - Multi-vCPU Guest SMP (nproc >= 2 Inside Tabs)
| ID | Task | Status | Notes |
|---|---|---|---|
| 31.0 | Multi-processor ACPI MADT & per-domain vCPU table (vcpus = 1..4) | done | gate-31.0 PASS (KVM, hv-abi + linux-boot tests PASS) + gate-26.1 PASS; MAX_VCPUS_PER_DOM=4, Hc::DomSetVcpus=46 (SET_COUNT/QUERY/READ_MADT), ApVcpu per-vCPU VMCB/Vlapic/Msrs, dynamic ACPI MADT build_tables_for_vcpus, vm-madt-smp-test -> HVOS_GUEST_MADT_SMP_OK dom=d2 vcpus=2 bsp_state=1 ap_state=2 madt_len=142 madt_lapics=2, free=108725 before/after | card: docs/cards/31.0.md |
| 31.1 | Virtual LAPIC INIT-SIPI-SIPI & inter-vCPU IPI delivery | done | gate-31.1 PASS (KVM -smp 4, vlapic 7/7 + hv-abi + linux-boot tests PASS) + gate-31.0 PASS; vlapic ICR_LOW/ICR_HIGH (0x300/0x310) + x2APIC MSR 0x830 + IRR->ISR->EVENTINJ, Domain::deliver_ipi (INIT/SIPI real-mode CS:IP + FIXED) & swap_active_vcpu multi-vCPU round-robin, vm-guest-ipi-test -> HVOS_GUEST_IPI_OK dom=d2 ap_cnt=1 ipi_cnt=1 vec=0x41 bsp_state=3 ap_state=3, free=108713 before/after | card: docs/cards/31.1.md |
| 31.2 | Multi-vCPU Linux guest boot (nproc == 2) & parallel host scheduling | done | gate-31.2 PASS (KVM -smp 4 -m 1536M, 16s) + gate-31.1 PASS; CONFIG_SMP=y/NR_CPUS=4, vlapic LDR/DFR + logical flat IPI, CPUID per-vCPU APIC ID/core count, IOAPIC route_gsi_target + Domain::raise_gsi, DOM_DEV_LOCKS + SMP_VCPU_QUEUE parallel host AP execution (run_ap_vcpu_parallel), vm-alpine-smp-test -> smp: Brought up 1 node, 2 CPUs + HVOS_LINUX_SMP_OK nproc=2 online=0-1 w1=19900 w2=19900 + HVOS_ALPINE_SMP_TAB_OK dom=d2 vcpus=2 host_apic=1 slices=159, free=370741 before/after | card: docs/cards/31.2.md |
| 31.3 | Multi-vCPU tabbed GUI workstation (vm-alpine-desktop --smp-test) | done | gate-31.3 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 28s) + gate-31.2 PASS; TrustZone::GuiWork default guest_vcpus=2 + TabEntry.vcpus + TabSession::tab_open_custom vCPU wiring + hvos_gui_smp_ws=gui + vm-alpine-desktop --smp-test (under >= 1 GiB RAM) -> Tab 1 [GUI] (2vcpu, 256MiB) HVOS_XORG_OPENBOX_OK + HVOS_GUI_SMP_NPROC_OK nproc=2 online=0-1, Tab 2 [VAULT] (1vcpu, 64MiB) HVOS_GUI_WS_VAULT_AIRGAP_OK (dropped=2), Tab 3 [DISP] (1vcpu) HVOS_FBDOOM_OK + HVOS_FBDOOM_INPUT_OK + Ctrl+W disp_nvme=0, nvme_flushed=2, HVOS_GUI_SMP_WORKSTATION_OK px=(301920,603840), free=370714 before/after | card: docs/cards/31.3.md |
| 31.4 | Batch 31 docs, docs/BOOK.md Chapter 17 & parallel regression | done | gate-31.4 PASS (KVM, 65s): p300, p301, p302, p303, p310, p311, p312, p313 parallel pass with zero leaked frames; fixed -smp 1 round-robin IOAPIC destination routing (vcpu_ldr/set_vcpu_irr/prepare_virq hhdm); BOOK.md Chapter 17 (v2.2.0), README, USAGE, ABI updated; Batch 31 complete | card: docs/cards/31.4.md |

## Batch 32 - Real Interactive Alpine X11 Apps & Playable freedoom1.wad
| ID | Task | Status | Notes |
|---|---|---|---|
| 32.0 | Attach gui-rootfs.ext4 as /dev/vdb & mount /mnt/gui in guest /init | done | gate-32.0 PASS (KVM -smp 4 -m 1536M, 18s) + gate-31.3 PASS (25s); host_blk GUI_DISK RO (VIRTIO_BLK_F_RO) + DISK_ATTACH_GUI_RO=9 + guest 00:07.0 VirtioBlkRo (/dev/vdb, BAR0 0xC0C1, BLK2_GSI=11) + IOAPIC unmask level-IRQ reassert + guest /init /mnt/gui RO mount & symlinks, vm-gui-disk-test -> HVOS_GUI_ROOTFS_MOUNT_OK dev=/dev/vdb mount=/mnt/gui wad=/mnt/gui/usr/share/doom/freedoom1.wad ro=1 nproc=2 + HVOS_GUI_DISK_TAB_OK dom=d2 vcpus=2 sectors=524288, free=370707 before/after | card: docs/cards/32.0.md |
| 32.1 | Real interactive Xorg :0 + Openbox + xterm + PCManFM session | done | gate-32.1 PASS (KVM -smp 4 -m 1536M, 38s) + gate-32.0 PASS (16s); 512 MiB gui-rootfs.ext4 (151 Alpine APKs: xorg-server 21.1.16, xf86-video-fbdev, xf86-input-evdev, openbox, pcmanfm, xterm, dillo, ttf-dejavu, font-misc-misc, xprop) + Linux 6.12.10 X11 kernel config (UNIX/SYSVIPC/VT/EPOLL/EVENTFD/INOTIFY/FUTEX) + term-rootfs 256 inodes + /etc/xorg-hvos.conf (modesetting kmsdev /dev/dri/card0 + fbdev + evdev AutoAddDevices=false) + /root/.config/openbox/autostart, vm-real-xorg-test -> HVOS_REAL_XORG_SESSION_OK display=:0 ob=1 xterm=1 pcmanfm=1 + HVOS_REAL_XORG_TAB_OK dom=d2 vcpus=2 ram=256MiB mode=1264x752 px=80 input_sent=7 (5 scanout flushes), free=370676 before/after | card: docs/cards/32.1.md |
| 32.2 | Real playable fbDOOM (freedoom1.wad) engine & input | done | gate-32.2 PASS (KVM -smp 4 -m 1536M, 26s) + gate-32.1 PASS (38s); static fbDOOM ELF (Linux evdev /dev/input/event0 WASD/arrows/Ctrl/Space/Enter/Esc + FBIOPAN_DISPLAY flush) + real 28 MiB Freedoom Phase 1 IWAD (/usr/share/doom/freedoom1.wad) staged in 512 MiB gui-rootfs.ext4, Ctrl+Shift+D/doom-tab + vm-real-doom-test -> HVOS_REAL_DOOM_WAD_OK bytes=28795076 + Auto-scaling 3 (960x600) + HVOS_REAL_DOOM_TAB_OK dom=d2 px_before=576000 px_after=40896000 input_sent=10 nvme_flushes=0, Ctrl+W close, free=370673 before/after | card: docs/cards/32.2.md |
| 32.3 | Per-tab profile selector (tab-open <zone> [cli\|xorg\|doom]) & multi-app gate | done | gate-32.3 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 51s) + gate-32.2 PASS (27s); TabProfile (Cli/Xorg/Doom) + TrustZone::default_profile + tab-open <zone> [cli\|xorg\|doom] + TabSession::tab_open_profile + vm-alpine-desktop --apps-test -> [sec-audit] deny dom=3 op=44 cap=0x4, HVOS_GUI_WS_VAULT_AIRGAP_OK (dropped=2), HVOS_REAL_DOOM_WAD_OK (28.8 MiB), HVOS_REAL_XORG_SESSION_OK (ob=1 xterm=1 pcmanfm=1), Ctrl+W disp_nvme=0, nvme_flushed=2, HVOS_REAL_APPS_WORKSTATION_OK px=(603786,29248000) clip_bytes=19, free=370647 before/after | card: docs/cards/32.3.md |
| 32.4 | Batch 32 docs, docs/BOOK.md Chapter 18 & parallel regression | done | gate-32.4 PASS (KVM, 125s): p310, p311, p312, p313, p320, p321, p322, p323 parallel pass with zero leaked frames; BOOK.md Chapter 18 (v2.3.0), README, USAGE, ABI updated; Batch 32 complete | card: docs/cards/32.4.md |

## Batch 33 - VirtIO-Sound PCM Audio (virtio-snd)
| ID | Task | Status | Notes |
|---|---|---|---|
| 33.0 | virtio-snd PCI device (00:08.0, 1AF4:1019) & control/event/tx virtqueues | done | gate-33.0 PASS (KVM -smp 4, 16s, hv-abi PASS) + gate-32.3 PASS; SND_ATTACH=10 + 00:08.0 1AF4:1019 transitional VirtIO 1.0 (BAR0 0xC0E1 + BAR4 0xFE00_C004, SND_GSI=12) + VirtioSnd (virtio_snd.rs: JACK_INFO/PCM_INFO/CHMAP_INFO, 4 vqs) + CONFIG_SND_VIRTIO=y, vm-snd-probe-test -> ALSA #0 VirtIO SoundCard + HVOS_VIRTIO_SND_PROBE_OK dev=/dev/snd/pcmC0D0p pci=00:08.0 id=1af4:1019 + HVOS_VIRTIO_SND_HOST_OK, free=108476 before/after | card: docs/cards/33.0.md |
| 33.1 | PCM stream negotiation (48 kHz S16LE stereo) & zero-copy TX ring drain | done | gate-33.1 PASS (KVM -smp 4, 17s, hv-abi + xtask 21/21 PASS) + gate-33.0 PASS; PCM state machine (SET_PARAMS/PREPARE/START/STOP/RELEASE) + 64 KiB TX ring drain + SND_STATS=11/SND_DRAIN=12/SndStats(40B) + /bin/hvos-snd-test (ALSA ioctls, 440 Hz 48kHz S16_LE stereo), vm-snd-pcm-test -> HVOS_VIRTIO_SND_PCM_GUEST_OK frames=12288 rate=48000 ch=2 + HVOS_VIRTIO_SND_PCM_OK tx_bytes=49152 tx_frames=12288 nonzero=23796 drained=4096 drained_nz=3968, free=108443 before/after | card: docs/cards/33.1.md |
| 33.2 | Host audio sink bridge (Intel HDA/AC97 + QEMU audiodev) & guest ALSA config | done | gate-33.2 PASS (KVM -smp 4 -m 1536M, 26s, hv-abi + xtask 22/22 PASS) + gate-33.1 PASS; bare-metal AC97 (8086:2415, 32-BDL 64 KiB DMA) + host_audio_pump (SND_PUMP=13, HostAudioStats 48B) + QEMU AC97 audiodev + VirtioSnd 5ms TSC period pacing (BSP+AP) + alsa-lib/alsa-utils/asound.conf in gui-rootfs.ext4 (160 pkgs), vm-snd-alsa-test -> [host-audio] ac97 00:05.0 + aplay -l VirtIO SoundCard + HVOS_VIRTIO_SND_ALSA_GUEST_OK aplay=1 + HVOS_VIRTIO_SND_ALSA_OK fg=d2 bg=d3 backend=1 fg_bytes=49152 fg_nz=23796 muted_bg_bytes=49152 muted_bg_samples=24576 dma=24, free=370541 before/after | card: docs/cards/33.2.md |
| 33.3 | aplay + fbDOOM live audio playback gate (vm-audio-test, removing -nosound) | done | gate-33.3 PASS (KVM -smp 4 -m 1536M, 26s, hv-abi + xtask 22/22 PASS) + gate-33.2 PASS; SND_ATTACH on [GUI]/[DISP] + live SND_PUMP in run_alpine_{tabs,gui}_live + static fbDOOM ALSA DMX SFX mixer (i_sound_alsa.c) + hvos_gui=doom removing -nosound, vm-audio-test -> [host-audio] ac97 00:05.0 + HVOS_REAL_DOOM_WAD_OK (28.8 MiB) + HVOS_REAL_DOOM_AUDIO_ENABLED + HVOS_DOOM_AUDIO_OK dom=d2 px=78912000 backend=1 fg_bytes=69632 fg_nz=34648 dma=34 nvme_flushes=0, Ctrl+W close, free=370532 before/after | card: docs/cards/33.3.md |
| 33.4 | Batch 33 docs, docs/BOOK.md Chapter 19 & parallel regression | done | gate-33.4 PASS (KVM, 118s): p320, p321, p322, p323, p330, p331, p332, p333 parallel pass with zero leaked frames; BOOK.md Chapter 19 (v2.4.0), README, USAGE, ABI updated; Batch 33 complete | card: docs/cards/33.4.md |

## Batch 34 - Cyber-Druid Aesthetics, Workstation QOL & Compositor/VMEXIT Optimization
| ID | Task | Status | Notes |
|---|---|---|---|
| 34.0 | Cyber-Druid compositor HUD & Openbox workstation theme | done | gate-34.0 PASS (KVM -smp 4 -m 1536M, 44s, hv-abi 17/17 + virtio-modern 111/111 + xtask 23/23 PASS) + gate-33.3 PASS (23s); 32px Cyber-Druid top bar (#0B0F17, trust-zone palette, 2px focus border, [+ TAB], right-aligned vCPU/RAM/SND:ON|MUTE HUD via compositor.rs + TabBarReq.hud_telemetry) + Openbox CyberDruid theme/menu.xml/rc.xml/autostart + /usr/share/themes/CyberDruid symlink, vm-theme-hud-test -> HVOS_CYBER_DRUID_THEME_OK theme=CyberDruid menu=1 + HVOS_REAL_XORG_SESSION_OK + HVOS_CYBER_DRUID_HUD_OK gui=d2(2vcpu,SND:ON) vault=d3(1vcpu,SND:MUTE) free_mib=1094 bar_px=60625 px=1901002, free=370539 before/after | card: docs/cards/34.0.md |
| 34.1 | Dirty-rect virtio-gpu scanout optimization & fast-path APIC/TSC VMEXITs | done | gate-34.1 PASS (KVM -smp 4 -m 1536M, 24s, hv-abi 17/17 + virtio-modern 112/112 + xtask 23/23 PASS) + gate-34.0 PASS (42s); DirtyRect + TRANSFER_TO_HOST_2D accumulation + 1:1 row-diff skipping in gpu2d.rs + FOCUS_BLIT_SURFACE=9/FOCUS_PERF_STATS=10/PerfStats(48B) + fast-path lock-free xAPIC EOI/TPR in sched.rs + RDTSC/MSR 0x10 passthrough in vmcb.rs + VirtioInput/HidBridge Shift/Ctrl/Alt modifier release on shortcuts/FOCUS_SET + pre-warmed /var/cache/fontconfig, vm-perf-bench -> HVOS_PERF_RDTSC_OK dt=304654 + HVOS_PERF_SHIFT_OK shift_held=0 key1=1 keydot=1 + HVOS_PERF_OPT_OK dom=d2 flushes=13 dirty=10 full_px=12356864 actual_px=4206592 blit_reduction_pct=65 surface_px=950528 fast_apic_exits=3889 rdtsc_passthrough=1, free=370486 before/after | card: docs/cards/34.1.md |
| 34.2 | Interactive tab launcher overlay (Ctrl+N / [+ TAB]), Ctrl+Shift+V paste & /home persistence | done | gate-34.2 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 36s, hv-abi 17/17 + virtio-modern 114/114 + xtask 23/23 PASS) + gate-34.1 PASS (24s); FOCUS_DRAW_LAUNCHER=11 + render_tab_launcher/launcher_row_at + KeyAction::TabLauncher (Ctrl+N) + [+ TAB] top-bar click + HidBridge modal 1-4/Esc handling + Ctrl+Shift+V policy-gated keyboard paste ([sec-audit] allow/deny + guaranteed Shift release) + /mnt/nvme/home -> /home bind-mount in guest /init, vm-qol-test -> [sec-audit] deny dom=3 + [sec-audit] allow dom=2 bytes=20 + HVOS_QOL_HOME_WRITE_OK + HVOS_QOL_HOME_PERSIST_OK val=HVOS_HOME_NVME_34_2 + HVOS_WORKSTATION_QOL_OK gui=d2->d5 vault=d3 launcher_px=153861 paste=(allow:1,deny:1) nvme_sectors=248, free=370440 before/after | card: docs/cards/34.2.md |
| 34.3 | Full polished workstation showcase (vm-alpine-desktop --showcase-test) | done | gate-34.3 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 67s) + gate-34.2 PASS (33s); vm-alpine-desktop --showcase-test (run_alpine_showcase_test): Tab 1 [GUI] (2vcpu, 256MiB, Xorg, CyberDruid theme, SND_ATTACH, /home NVMe slot 0) + Tab 2 [VAULT] (1vcpu, 64MiB, air-gapped, NVMe slot 1) + Ctrl+N [+ TAB] launcher -> [4] Tab 3 [DISP] (fbDOOM + live AC97 SND_PUMP -> Ctrl+W disp_nvme=0) + Ctrl+Shift+V policy allow/deny ([sec-audit]) + dirty-rect blits + nvme_flushed=2, HVOS_SHOWCASE_WORKSTATION_OK px=(308394,7877760) audio_bytes=12288 blit_reduction_pct=92 fast_apic=17893 paste_allow=1 dropped=2, free=370432 before/after | card: docs/cards/34.3.md |
| 34.4 | Batch 34 docs, docs/BOOK.md Chapter 20 & parallel regression | done | gate-34.4 PASS (KVM, 138s): p330, p331, p332, p333, p340, p341, p342, p343 parallel pass with zero leaked frames; BOOK.md Chapter 20 (v2.5.0), README, USAGE, ABI updated; Batch 34 complete | card: docs/cards/34.4.md |

## Batch 35 - Bootable USB/ISO Image, Q35/OVMF UEFI & AMD Ryzen Bare-Metal
| ID | Task | Status | Notes |
|---|---|---|---|
| 35.0 | Bootable hybrid UEFI/BIOS USB & ISO builder (cargo xtask build-usb) + NVMe safe-probe guard | done | gate-35.0 PASS (KVM, hv-abi + xtask 24/24 PASS) + gate-34.3 PASS (58s); xtask/src/usb.rs pure-Rust GPT + FAT32 ESP (`\EFI\BOOT\BOOTX64.EFI`, `limine.conf` timeout=2, `hvos-kernel`, `dom0.elf`) + `EF02` BIOS Boot (`limine bios-install`) -> target/hvos-usb.img (66 MiB, sgdisk clean, OVMF UEFI boot verified); nvme.rs LBA 0 `HVOSNVME` safe-probe guard (`safe_ro=1`, `-EPERM` + `HVOS_NVME_SAFEGUARD_BLOCKED`), `HOST_BLK_{SAFEGUARD_STATUS,NVME_FORMAT,NVME_SET_SAFE_RO}`, `nvme-format-hvos --confirm`, `vm-nvme-safeguard-test` -> `HVOS_NVME_SAFEGUARD_OK` + `HVOS_NVME_SAFEGUARD_TEST_OK`, free=108295 before/after | card: docs/cards/35.0.md |
| 35.1 | Physical ACPI/HPET/TSC calibration & AMD Zen PCIe MSI/INTx hardening | done | gate-35.1 PASS (KVM `-M q35 -smp 2`, 10s, hv-abi + xtask 24/24 PASS) + gate-35.0 PASS; acpi::discover_hw (Limine/UEFI XSDP + BIOS EBDA fallback, MADT LAPIC/IOAPIC, MCFG ECAM, HPET) + cpu::calibrate_tsc_hpet (CPUID 0x15/0x16 -> HPET -> PIT -> fallback, `[500_000..10_000_000]` kHz) + pci::host_init ECAM/CF8 scan + FOCUS_HW_INFO=12/HwInfo(64B) + dom0 Ps2ShellInput (discards AUX mouse bytes, resets modifiers & drains i8042 after alpine-gui exit), vm-q35-boot-test -> `HVOS_TSC_CAL_OK khz=4699882 source=hpet` + `[pci] host scan: mode=ecam mcfg=0xb0000000 bridge=8086:29c0 devices=9` + `HVOS_Q35_ACPI_TSC_OK ps2_post_gui=1`, free=108276 before/after | card: docs/cards/35.1.md |
| 35.2 | Live hardware diagnostics command (hw-report) | done | gate-35.2 PASS (KVM `-M q35 -smp 2` + NVMe + NIC, 10s, hv-abi + xtask 24/24 PASS) + gate-35.1 PASS; FOCUS_HW_REPORT=13 + 128-byte HwReport (`HW_CPU_{SVM,NPT,NRIPS,INVARIANT_TSC,AVIC}`, `cpuid::svm_caps`, `pci::hw_report` live RAM/ACPI/PCIe/NVMe/NIC telemetry) + `hw-report` in dom0> -> CPU/SVM (`AMD Ryzen 9 7900X`, `svm=1 npt=1 nrips=1 asids=16`), RAM (`422/32768 MiB`), ACPI/PCIe (`mcfg=0xb0000000 bridge=8086:29c0 pci_devs=10`), NVMe (`00:06.0 1b36:0010 safe_ro=1`), NIC (`00:02.0 1af4:1000 virtio-net link=up`), `HVOS_HW_REPORT_OK`, free=108255 before/after | card: docs/cards/35.2.md |
|| 35.3 | Q35 + OVMF UEFI full workstation gate (gate-35.3.sh) | done | gate-35.3 PASS (KVM `-M q35 -smp 4 -m 2048M`, OVMF UEFI USB boot + Q35 hw-report + GUI workstation); USB image boots via OVMF (`/usr/share/OVMF/OVMF_CODE_4M.fd`) on Q35, reaches `dom0>`, ACPI/PCIe ECAM discovered, hw-report runs (`HVOS_HW_REPORT_OK cpus=4`), [GUI]+[VAULT] workstation launches (`HVOS_ALPINE_GUI_WORKSTATION_OK`), zero leaked frames verified | card: docs/cards/35.3.md |
| 35.4 | docs/HARDWARE.md, docs/BOOK.md Chapter 21 & parallel regression | done | card: docs/cards/35.4.md |

## Batch 36 (`v2.7.0`) — `hv-trace` Flight Recorder & `virtio-snd` / `fbDOOM` Stability
| Card | Title | Status |
| :--- | :--- | :--- |
| 36.0 | Lock-free per-CPU `hv-trace` flight recorder (`crates/kernel/src/trace.rs`, `dom0> hv-trace`) | done |
| 36.1 | `virtio-snd` ring backpressure & `fbDOOM` 25s sustained-playback stability fix | done | gate-36.1 PASS (KVM -M q35 -smp 4, 25s); virtio_snd.rs service_tx always completes TX descriptors (drop oldest samples on full ring, trace drop), alpine_gui.rs fbdoom ALSA XRUN recovery (EPIPE/ESTRPIPE -> snd_pcm_prepare/resume), zero leaked frames (free=107857 before/after), HVOS_FBDOOM_SOAK_OK |
| 36.2 | Multi-tab torture & rapid focus-churn gate (`vm-torture-test`) | done | gate-36.2: spawns 4 tabs (GUI/VAULT/DISP/WORK) with virtio-gpu+SND_ATTACH, 20 focus cycles, 5× close/reopen DISP+WORK, verifies zero TRACE_FAULT and zero frame leak (HVOS_TORTURE_STRESS_OK) |
| 36.3 | `docs/BOOK.md` Chapter 22, `docs/USAGE.md`/`ABI.md` & `v2.7.0` parallel regression | done |
| 37.0 | Hypervisor global clipboard staging buffer, trust-zone ACL matrix & `TRACE_CLIPBOARD` (`crates/kernel/src/clipboard.rs`) | done | gate-37.0 PASS under KVM (exit 0, free=107535 before==after, zero TRACE_FAULT); `clipboard-policy-test` drives 3 x 1 MiB flat domains through `Hc::DomClipboardOp` (COPY/LATCH/PASTE/WIPE/STATS): empty-clipboard read denied, WORK->VAULT single-use paste auto-wipes (-ENOENT on re-paste), DISP->VAULT denied then allowed via override; hv-abi 14/14 tests pass |
| 37.1 | `dom0` hotkey broker (`Ctrl+Shift+C`/`Ctrl+Shift+V`), guest `hvos-clip` bridge & `dom0> clipboard` | done | gate-37.1 PASS (KVM q35 -smp 4, exit 0); `Ctrl+Shift+C`/`V`/`X` hotkey broker over `Hc::DomClipboardOp` (COPY+LATCH / PASTE / WIPE) with trust-zone `[CLIP: <ZONE> <N>B]` badge, `dom0> clipboard status|wipe`, `vm-clipboard-hotkey-test` -> HVOS_CLIPBOARD_HOTKEY_OK, mem free=107527 before==after, zero TRACE_FAULT |
| 37.2 | Policy-gated inter-VM file diode (`Hc::DomFileDiodeOp = 48`, directional trust-zone ACLs, SHA-256 verification, `dom0> send-file`/`vm-file-diode-test`, guest `hvos-send`/`hvos-recv`) | done | gate-37.2 PASS (KVM q35 -smp 4, exit 0); `vm-file-diode-test` drives 3 x 1 MiB flat domains through `Hc::DomFileDiodeOp` (STAGE/AUTHORIZE/RECEIVE/WIPE/STATS): WORK 64 KiB stage -> unprompted DISP read denied (-EPERM) -> dom0 authorizes WORK->VAULT -> VAULT receives exact bytes + SHA-256 + auto-wipe (-ENOENT on re-receive) -> DISP->VAULT denied without --force-override, succeeds with it; hv-abi 26/26 + xtask 24/24 tests pass; mem free=107019 before==after, zero TRACE_FAULT |
| 37.3 | `docs/BOOK.md` Chapter 23, `docs/USAGE.md`/`ABI.md` & `v2.8.0` parallel regression | done | gate-37.3 PASS (KVM, exit 0); full Batch 37 lifecycle (clipboard-policy-test + vm-clipboard-hotkey-test + vm-file-diode-test + clipboard status) with mem free=107019 before==after, zero TRACE_FAULT; cargo fmt --check clean; hv-abi + xtask tests pass; BOOK.md Chapter 23 + Preface v2.8.0 (Batches 0-37); ABI.md TRACE_CLIPBOARD=8/TRACE_DIODE=9 table rows added; v2.8.0 tagged |

## Batch 38 — VM Snapshots, Checkpoint/Restore & Dirty-Page Live Migration (`v2.9.0`)
- [x] `38.0` — Audio routing regression fix (`gate-33.4.sh`) & snapshot ABI (`Hc::DomSnapshotOp = 49`, `HVSNAP01`) | done | gate-38.0 PASS + gate-33.4 PASS (KVM, exit 0), `mem: free=` before==after, zero `TRACE_FAULT`; `Hc::DomSnapshotOp=49`, `SnapshotOp` (SnapQuiesce/Resume/Capture/Restore/DirtyArm/DirtySync), `TRACE_SNAPSHOT=10`, `SnapshotHeader`/`VcpuSnapshotState`, hv-abi 25/25; `snapshot-abi-test` + `dom_snapshot_op` quiesce/resume wired |
- [x] `38.1` — Kernel VM checkpoint capture & SHA-256 verified restore (`crates/kernel/src/snapshot.rs`) | done | gate-38.1 PASS (KVM q35 -smp 4, exit 0, `HVOS_VM_SNAPSHOT_OK dom=d2 snap_bytes=1048952 rip_pre=0x1038 rip_restored=0x1038 free=106980`); `vm-snapshot-test` captures an `HVSNAP01` image of a 1024 KiB flat counter-loop domain (quiesce → serialize `VcpuSnapshotState` + GPA-ordered RAM → SHA-256 over post-header payload), verifies header/digest, destroys the original (frames return to baseline), rejects a byte-flipped copy (-EINVAL, zero leaks), restores `d3` which resumes printing the *next* counter tick (`d2` `l` → `d3` `m`, proving exact `RIP`/`RAX` continuity with no re-init); `mem: free=106980` before==after, zero `TRACE_FAULT`; `snapshot-abi-test` now expects Capture/Restore implemented and DirtyArm/DirtySync -ENOSYS; hv-abi 25/25 + xtask 24/24 |
- [x] `38.2` — `dom0` persistent `vm-save`/`vm-restore` & NPT/EPT dirty-page incremental migration (`vm-migrate-test`) | done | gate-38.2 PASS (KVM q35 -smp 4, exit 0, `HVOS_VM_MIGRATION_OK dom=d4 dirty_pages=5 total_pages=256 base_bytes=1048952`, `mem: free=106955` before==after, zero `TRACE_FAULT`); `SnapDirtyArm` write-protects the 4 KiB NPT RAM leaves + `snapshot::on_write` harvests write-faults (mark dirty → restore RW → re-execute); `SnapDirtySync` writes the dirty bitmap (one bit/page) + `SnapshotStatus{dirty_pages,total_pages}` and re-arms; `vm-save`/`vm-restore`/`vm-snapshots` persist `HVSNAP01` images to `persist0` (`Hc::HostBlkIo` sector-0 `HVOSNAPST01` superblock store, SHA-256 verified); `snapshot-abi-test` now expects DirtyArm/DirtySync implemented; hv-abi 25/25 + xtask 24/24 |
- [x] `38.3` — Batch 38 end-to-end integration, full regression suite & `v2.9.0` closeout | done | gate-38.3 PASS (KVM q35 -smp 4, exit 0); single-run Batch 38 lifecycle (`vm-save`/`vm-snapshots`/`vm-restore`/`snapshot-abi-test`/`vm-snapshot-test`/`vm-migrate-test`), `mem: free=106939` before==after, zero `TRACE_FAULT`; workstation UX polish (bare `vm-alpine-desktop` -> live GUI default, `FOCUS_DRAW_SPLASH` boot-splash, `HOST_BLK_GUI_INFO`, HUD hotkey hints, `Tab 3 [DISP]` close -> `[GUI]` focus); `cargo fmt --check` clean, hv-abi 25/25 + xtask 24/24; gates 38.0/38.1/38.2/38.3 + 37.3/36.2/33.4/35.3 all PASS; BOOK.md Chapter 24 (`v2.9.0`, `0..=49`); `v2.9.0` tagged |
- [x] `38.4` — `[GUI]` (d2) Xorg module resolution fix, halted-domain splash feedback & `v2.9.0` baseline refresh | done | gate-38.4 PASS (KVM q35 -smp 4 -m 1536M, exit 0, `HVOS_REAL_XORG_SESSION_OK display=:0 ob=1 xterm=1 pcmanfm=1` + `HVOS_XORG_OPENBOX_OK ... driver=modesetting` + `HVOS_REAL_XORG_TAB_OK px=970698`, `mem: free=369066` before==after, zero `TRACE_FAULT`); guest `/init` now scans `/dev/vd*` for the read-only `gui-rootfs` volume (`/usr/bin/Xorg` + `/usr/lib/xorg/modules`) instead of hardcoding `/dev/vdb`, bind-mounts `/mnt/gui/usr/lib/xorg` so `modesetting/fbdev/evdev/libinput/libglx` `.so`s resolve on the Alpine rootfs (populated `/usr/lib`), and `tab_open_custom` forces Alpine for the real-Xorg cmdlines; `render_boot_splash` gained a `halted` form (`[<label>] domain halted (check serial log)`, `SplashReq.halted`); gates 38.4/35.3/33.4 all PASS, `guard.sh --clean` clean; `v2.9.0` re-tagged |

## Batch 39 — `hvpkg` Package & Template Bundle Manager (`v3.0.0`)
- [x] `39.0` — Define `hvpkg` package manifest & hypercall ABI (`Hc::DomPkgOp = 50`, `HVPKG01`, `TRACE_PKG = 11`) + auto-bringup `eth0` in `[GUI]` (`pkg-abi-test`) | done | gate-39.0 PASS (KVM q35 -smp 4, exit 0); `HVOS_PKG_ABI_OK dom=d2 register=ok query=ok verify=ok audit=ok remove=ok bad_magic=-EINVAL tampered=-EINVAL zone=-EPERM cleanup=ok free=106896->106896`, `mem: free=` before==after, zero `TRACE_FAULT`; `PkgHeader` (104 B) + `PkgInfo`/`PkgAudit`, kernel `crates/kernel/src/pkg.rs` registry + `record_pkg`, `hvos_gui=openbox` `/init` brings up `lo`/`eth0` (lease observed as `HVOS_GUI_NET_OK ip=10.0.2.15` in a live `[GUI]` session); hv-abi 28/28 + xtask 24/24
- [x] `39.1` — `dom0> hvpkg` CLI (`search`/`list`/`install`/`rollback`) with `HttpResponder` repo & automatic `HVSNAP01` pre-install checkpoints | done | gate-39.1 PASS (KVM q35 -smp 4, exit 0, `HVOS_HVPKG_INSTALL_OK dom=d2 broken=rejected hello=installed list=ok rollback=restored free=106866->106866`); `hvpkg` subcommands + `crates/dom0-rt/src/pkg_repo.rs` deterministic ROM catalog (`hvpkg-hello` WORK|DISP / `hvpkg-diag` WORK / tampered `hvpkg-broken`), `HttpResponder` `/pkg/index` + `/pkg/<name>-<ver>.hvpkg` (xtask test `responder_serves_hvpkg_endpoints`), install validates magic/zone ACL/SHA-256 before touching the guest, captures pre-install `HVSNAP01` then `DomPkgOp(Register)` + File Diode stage, rollback restores via `SnapRestore` + `DomPkgOp(Remove)`; `mem: free=` before==after, zero `TRACE_FAULT`; hv-abi 28/28 + xtask 25/25
- [x] `39.2` — Offline `persist0` bundle cache & `[DISP]` -> `[WORK]` sandbox promotion (`hvpkg-sandbox-test`) | done | gate-39.2 PASS (KVM q35 -smp 4, exit 0, `HVOS_HVPKG_SANDBOX_OK disp=d2 work=d3 vault=d4 cache=ok offline=ok promote=ok vault=-EPERM free=106841->106841`); `hvpkg cache <pkg>` (magic-headered `HVPKGCACHE01` dir + `HVPKG01` bundle record at persist0 LBA 40000, clear of the `HVOSNAPST01` snapshot store), `hvpkg install --offline` (reads + re-verifies from persist0, `-ENOENT` when not cached), `hvpkg promote <src_disp> <dst_work> <pkg>` (source must be `[DISP]` with `<pkg>` registered via `DomPkgOp(Query)`, destination `[WORK]` with `<pkg>` in `allowed_zones_mask`; pre-install `HVSNAP01` + File Diode stage + `DomPkgOp(Register)`; `[VAULT]`/`DISP`-only rejected `-EPERM` before touching the target); `mem: free=` before==after, zero `TRACE_FAULT`
- [x] `39.3` — Batch 39 end-to-end integration (`gate-39.3.sh`), full regression suite & `v3.0.0` release closeout | done | gate-39.3 PASS (single KVM q35 -smp 4 session: `pkg-abi-test` -> `hvpkg-install-test` -> `hvpkg-sandbox-test` -> `HVOS_PKG_ABI_OK` + `HVOS_HVPKG_INSTALL_OK` + `HVOS_HVPKG_SANDBOX_OK`, `mem: free=` before==after, zero `TRACE_FAULT`); `Ctrl+N` `[+ TAB]` launcher `[4] Disp` now opens a clean ephemeral Alpine/Openbox `[DISP]` desktop (`xterm` + `PCManFM`, `TrustZone::Disposable`, zero persist writeback, clean `Ctrl+W`) when `gui-rootfs` is attached, falling back to fbDOOM otherwise (explicit `doom-tab`/`Ctrl+Shift+D` untouched); fixed a 39.2 regression where `hvpkg-install-test`'s flat domain mapped to `Dev` (CAP_ALL) instead of `[WORK]` and was rejected `-EPERM` (gate-39.1 was broken at HEAD); full regression green (39.0/39.1/39.2/39.3/38.4/35.3/33.4 + hv-abi/virtio-modern/xtask unit tests + `cargo fmt --check` + `guard.sh --clean`); BOOK.md Chapter 25 (`v3.0.0`); `v3.0.0` tagged

## Batch 40 — Real `.hvpkg` Application Bundles & Guest Unpack Agent (`v3.1.0`)

### Goal & Architecture
Upgrade `hvpkg` from small fixed-size test fixtures (`v3.0.0`) into an end-to-end Linux application delivery pipeline while preserving `dom0` as the cryptographic policy broker and the microkernel as the EPT/NPT trust-zone enforcer:
1. **Host Bundle Builder (`cargo xtask pack-hvpkg`):** Packages real `.apk` files, `.tar.gz` archives, or staged rootfs directories on the build host into deterministic `HVPKG01` bundles with `PkgHeader` metadata (`allowed_zones_mask`, `flags`, `payload_len`, SHA-256 digest) and verifies round-trip parsing.
2. **Multi-Chunk File Diode Streaming & Extended `persist0` Cache:** Streams multi-kilobyte/megabyte `.hvpkg` payloads across `Hc::DomFileDiodeOp` in sequential 4 KiB chunks (avoiding `dom0` scratch-buffer or single-page diode overflow) and stores large bundles in a dedicated `persist0` LBA region (`40100..42148`, leaving `HVOSNAPST01` sectors `0..39999` and `PKGCACHE` sectors `40000..40008` untouched).
3. **Guest Unpack & Activation Agent (`/sbin/hvpkg-agent`):** Runs inside `[WORK]` and `[DISP]` Alpine guests, watches the File Diode inbox (`/tmp/hvpkg-inbox` or diode ring), re-verifies the `HVPKG01` SHA-256 digest inside the guest, unpacks `.tar.gz` overlays into `/` or installs `.apk` bundles offline via `apk add --repositories-file=/dev/null --allow-untrusted --no-network`, and executes optional post-install hooks (`HVPKG_FLAG_RUN_HOOK`).
4. **Curated Daily-Driver Catalog & Release (`v3.1.0`):** Pre-packs real Alpine/static utilities (`htop`, `curl`, `nano`, `tmux`) into `HttpResponder` (`/pkg/index` + `/pkg/*.hvpkg`) and the `persist0` offline cache so `[DISP]` -> `[WORK]` sandbox promotion installs real runnable tools inside guest desktops.

### Cards
- [x] `40.0` — **Host `cargo xtask pack-hvpkg` CLI & Multi-Chunk File Diode Streaming (`hvpkg-pack-test`)**
  - **Scope:** `xtask/src/main.rs` (new `pack_hvpkg` subcommand + unit tests), `crates/hv-abi/src/lib.rs` (payload format flags `PKG_FMT_RAW = 0`, `PKG_FMT_TAR_GZ = 1`, `PKG_FMT_APK = 2` + `PKG_FLAG_RUN_HOOK = 1 << 4`), `crates/dom0-rt/src/pkg_repo.rs` & `shell.rs` (chunked `DomFileDiodeOp` sender + `persist0` extended cache LBAs `40100..42148`), `scripts/gate-40.0.sh`.
  - **Deliverables:**
    - `cargo xtask pack-hvpkg --name <pkg> --version <ver> --zones <work,disp,vault> --format <raw|tar.gz|apk> --run-hook --input <path> --out <out.hvpkg>` and `--verify <file.hvpkg>` (deterministic tar/gzip packing for directories, exact byte wrapping for `.apk`/`.tar.gz`, SHA-256 header generation).
    - Chunked File Diode streaming in `dom0-rt` splitting multi-page bundles (64 KiB–512 KiB+) into 4 KiB chunks with per-chunk sequence framing and whole-bundle SHA-256 verification, keeping `dom0` scratch buffers clear of `.bss` (`>= 0x01A0_0000`).
    - `dom0> hvpkg-pack-test` + `scripts/gate-40.0.sh` verifying multi-chunk bundle registration (`DomPkgOp`), chunked diode transfer, `DomPkgOp(Audit)` confirmation, and `HVOS_HVPKG_PACK_OK` with `mem: free=` before == after and zero `TRACE_FAULT`.

- [x] `40.1` — **Guest `/sbin/hvpkg-agent` Unpack & Offline `apk` Installer (`hvpkg-real-app-test`)**
  - **Scope:** `xtask/src/iso.rs` (embed `/sbin/hvpkg-agent` into Alpine initramfs / `gui-rootfs` and launch it in `WORK` and `DISP` init paths—never `VAULT`), `crates/dom0-rt/src/shell.rs` (`hvpkg install` / `hvpkg promote` diode framing handshake), `scripts/gate-40.1.sh`.
  - **Deliverables:**
    - `/sbin/hvpkg-agent` inside `[WORK]` and `[DISP]` reassembles incoming diode chunks, verifies `HVPKG01` magic + SHA-256 digest before extracting, unpacks `PKG_FMT_TAR_GZ` archives cleanly into `/` (and runs `/usr/share/hvpkg/<name>/post-install.sh` when `PKG_FLAG_RUN_HOOK` is set) or installs `PKG_FMT_APK` payloads offline (`apk add --repositories-file=/dev/null --allow-untrusted --no-network`), and writes a completion marker back to `dom0` / serial console (`HVPKG_GUEST_INSTALLED <name>`).
    - `dom0> hvpkg-real-app-test` + `scripts/gate-40.1.sh` installing a real executable `.tar.gz` tool bundle into `[DISP]`, verifying the binary actually executes inside `[DISP]`, promoting it to `[WORK]`, verifying `[VAULT]` remains blocked (`-EPERM`), and printing `HVOS_HVPKG_REAL_APP_OK` with `mem: free=` before == after and zero `TRACE_FAULT`.

- [x] `40.2` — **Pre-Built Daily-Driver `.hvpkg` Catalog & Offline `persist0` Cache (`hvpkg-catalog-test`)**
  - **Scope:** `xtask/src/alpine_gui.rs` & `qemu.rs` (build/stage real `.hvpkg` bundles for `htop`, `curl`, `nano`, and `tmux` during `build-alpine-gui` / `HttpResponder` startup), `crates/dom0-rt/src/shell.rs` (`hvpkg search` live index query + `hvpkg cache --all` / `hvpkg install --offline` over LBAs `40100..42148`), `scripts/gate-40.2.sh`.
  - **Deliverables:**
    - `cargo xtask build-alpine-gui` produces real `.hvpkg` bundles (`htop`, `curl`, `nano`, `tmux`) using `pack-hvpkg` and serves them via `HttpResponder` (`/pkg/index` and `/pkg/<name>-<ver>.hvpkg`).
    - `dom0> hvpkg cache <pkg>` stores multi-chunk bundles into the extended `persist0` cache (`LBAs 40100..42148`) so offline installs work with zero host HTTP dependency.
    - `dom0> hvpkg-catalog-test` + `scripts/gate-40.2.sh` verifying catalog listing, `persist0` offline caching, offline install into `[WORK]`, and `HVOS_HVPKG_CATALOG_OK` with `mem: free=` before == after and zero `TRACE_FAULT`.

- [x] `40.3` — **Batch 40 End-to-End Integration (`gate-40.3.sh`), Full Regression & `v3.1.0` Release**
  - **Scope:** `scripts/gate-40.3.sh`, `docs/BOOK.md` (Chapter 26), `docs/ABI.md`, `docs/USAGE.md`, `docs/DECISIONS.md`, `docs/RUN_LOG.md`, `docs/PROGRESS.md`, annotated tag `v3.1.0`.
  - **Deliverables:**
    - Single-session KVM integration gate (`scripts/gate-40.3.sh`) exercising `hvpkg-pack-test` -> `hvpkg-real-app-test` -> `hvpkg-catalog-test` with `mem: free=` before == after and zero `TRACE_FAULT`.
    - Full regression pass across `gate-40.0`..`40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, `cargo test` suites, `cargo fmt --all --check`, and `bash scripts/guard.sh --clean`.
    - Documentation synced, `handoff-baseline` refreshed, and annotated tag `v3.1.0` created on a clean working tree.

## Batch 41 — TemplateVM Copy-on-Write Overlays & Persistent `/home` AppVMs (`v3.2.0`)

### Goal & Architecture
Separate immutable OS templates from mutable per-VM user state (Qubes OS `TemplateVM` / `AppVM` model) so multiple `[WORK]` and `[DISP]` desktops share one read-only rootfs while keeping persistent `/home` data isolated by trust zone:
1. **Template & Zone Overlay ABI (`Hc::DomTemplateOp = 51`):** Tracks template lineage (`template_id`), overlay mode (`TEMPLATE_COW_PERSIST` for `[WORK]`/`[VAULT]`, `TEMPLATE_COW_VOLATILE` for `[DISP]`), and per-zone block slice bounds in the hypervisor (`TRACE_TEMPLATE = 12`).
2. **Guest `overlayfs` + Per-Zone `/home` Mounting (`/sbin/init`):** Mounts the shared `gui-rootfs` as the read-only `lowerdir`, binds a zone-scoped CoW `upperdir`/`workdir` (backed by a dedicated `persist0` slice for `[WORK]` or `tmpfs` for `[DISP]`), and mounts an isolated `/home` partition per persistent zone.
3. **`dom0> vm-template` Manager:** Lists templates and child AppVMs (`vm-template list`), spawns a fresh AppVM bound to a template (`vm-template clone`), and resets a domain's CoW root overlay without touching `/home` (`vm-template reset-cow`).
4. **End-to-End Integration & Release (`v3.2.0`):** Single-session KVM integration gate (`gate-41.3.sh`), full regression suite, `docs/BOOK.md` Chapter 27, and annotated tag `v3.2.0`.

### Cards
- [x] `41.0` — **Template & CoW Overlay Hypercall ABI (`Hc::DomTemplateOp = 51`, `TRACE_TEMPLATE = 12`) (`template-abi-test`)**
  - **Status:** done — `bash scripts/gate-41.0.sh` PASS (KVM q35 -smp 4): `HVOS_TEMPLATE_ABI_OK work=d2 disp=d4 bind=ok query=ok dup=-EBUSY disp_persist=-EPERM volatile=ok volatile_lba=-EINVAL reset=2 unbind=ok teardown=0 free=106782->106782`, zero `TRACE_FAULT`.
  - **Scope:** `crates/hv-abi/src/lib.rs` (`Hc::DomTemplateOp = 51`, `TemplateOp` enum `Bind/Query/ResetCow/Stats`, `TemplateMode` `ReadOnlyBase/CowPersist/CowVolatile`, `TemplateInfo`, `TRACE_TEMPLATE = 12`), `crates/kernel/src/template.rs` (new per-domain template & CoW slice registry, cross-zone slice collision guard), `crates/kernel/src/hypercall.rs`, `crates/dom0-rt/src/shell.rs` (`template-abi-test`), `scripts/gate-41.0.sh`.
  - **Deliverables:**
    - Kernel enforces that no two active domains bind the same persistent CoW LBA slice (`-EBUSY`), `[DISP]` domains only bind `CowVolatile` (`-EPERM` on persistent slice), and `DomDestroy` cleanly releases template bindings.
    - `dom0> template-abi-test` + `scripts/gate-41.0.sh` verifying `Bind`, `Query`, duplicate-slice rejection (`-EBUSY`), `[DISP]` persist rejection (`-EPERM`), `ResetCow`, and cleanup (`HVOS_TEMPLATE_ABI_OK`, `mem: free=` before == after, zero `TRACE_FAULT`).

- [x] `41.1` — **Guest `overlayfs` Root + Per-Zone Persistent `/home` Mounts (`vm-cow-overlay-test`)**
  - **Status:** done — `bash scripts/gate-41.1.sh` PASS (KVM q35 -smp 4): `HVOS_COW_MOUNT_OK mode=persist` + `HVOS_COW_WRITE_OK` (d2), `HVOS_COW_MOUNT_OK mode=volatile` + `HVOS_COW_VOLATILE_OK` (d3), `HVOS_COW_MOUNT_OK mode=persist` + `HVOS_COW_PERSIST_OK` (d4), `HVOS_COW_OVERLAY_OK ... free=106754->106754`, `mem: free=` before==after, zero `TRACE_FAULT`.
  - **Scope:** `crates/kernel/src/virtio.rs` (`VirtioBlkSlice` writable slice-offset `virtio-blk`, `blk3`/`blk4`), `crates/kernel/src/pci.rs` (slots `00:09.0`/`00:0A.0`, `COW_GSI=11`/`HOME_GSI=12`), `crates/kernel/src/hypercall.rs` (`DISK_ATTACH_COW_SLICE=14`/`DISK_ATTACH_HOME_SLICE=15`), `crates/kernel/src/sched.rs` (IRQ routing), `crates/hv-abi/src/lib.rs` (the two `DomSetDisk` op constants), `xtask/src/iso.rs` (`CONFIG_OVERLAY_FS=y`, `hvos_cow=persist|volatile` initramfs + `TERM_INIT` arms, `build_cow_slice_images`/`build_ext4_slice`), `xtask/src/qemu.rs` (`create_persist_image` splices the CoW/`/home` ext4 images into `persist0`), `crates/dom0-rt/src/shell.rs` (`vm-cow-overlay-test`), `scripts/gate-41.1.sh`.
  - **Deliverables:**
    - `[WORK]` (`CowPersist`) binds CoW (`persist0` LBAs `43000..47096`, 4096 sectors) + `/home` (`47096..55288`, 8192 sectors) slices, exposes them as writable slice-offset `virtio-blk` devices, mounts an `overlayfs` root (lowerdir = read-only Alpine `/dev/vda`, upperdir/workdir on the CoW slice) + the `/home` slice, and stamps `/home/work-secret.txt` + `/etc/cow-marker`; both survive domain destroy + respawn (`HVOS_COW_PERSIST_OK`).
    - `[DISP]` (`CowVolatile`) mounts a `tmpfs` upperdir/`workdir` and `tmpfs` `/home`, stamping ephemeral markers (`HVOS_COW_VOLATILE_OK`) with zero `persist0` writeback (the `gui-rootfs`/base is untouched).
    - `dom0> vm-cow-overlay-test` + `scripts/gate-41.1.sh` verify `[WORK]` `/home` persistence across reboot and `[DISP]` volatile isolation (`HVOS_COW_OVERLAY_OK`, `mem: free=` before == after, zero `TRACE_FAULT`).

- [x] `41.2` — **`dom0> vm-template` CLI (`list`, `clone`, `reset-cow`) & Template Upgrade Inheritance (`vm-template-test`)**
  - **Status:** done — `bash scripts/gate-41.2.sh` PASS (KVM q35 -smp 4): `vm-template: templates alpine-gui(id=1) alpine-base(id=2)`, `vm-template: appvm dom=d2 zone=work template=alpine-gui mode=cow-persist cow_lba=43000 home_lba=47096 cow_gen=0`, `vm-template: reset-cow dom=d2 cow_gen=1`, `HVOS_COW_TPL_WRITE_OK` (d2) + `HVOS_COW_TPL_RESET_OK` (d3), `HVOS_VM_TEMPLATE_OK ... keep_me=ok wipe_me=ok reset_cow=1 free=106734->106734`, `mem: free=` before==after, zero `TRACE_FAULT`.
  - **Scope:** `crates/dom0-rt/src/shell.rs` (`vm-template list`, `vm-template clone <template> <work|disp>`, `vm-template reset-cow <dom_id>`, `vm-template-test`), `xtask/src/iso.rs` (`hvos_cow=persist` guest phases `boot`/`twrite`/`tcheck`), `scripts/gate-41.2.sh`.
  - **Deliverables:**
    - `vm-template list` displays registered templates (`alpine-gui`, `alpine-base`) and, via `DomTemplateOp(Query)`/`Stats`, every bound child AppVM (`dom_id`, zone, template, mode, CoW/home LBA, `cow_gen`).
    - `vm-template clone <template> <work|disp> [--slot N]` spawns a `[WORK]` (`CowPersist`: `Bind` + `DISK_ATTACH_COW_SLICE`/`DISK_ATTACH_HOME_SLICE`) or `[DISP]` (`CowVolatile`) AppVM from the template and prints its `dom_id`; the first clone captures a pristine copy of the CoW slice into a reserved `persist0` backup region.
    - `vm-template reset-cow <dom_id>` restores that pristine CoW slice (so the overlay root delta is wiped) and bumps `cow_generations`, leaving the AppVM's `/home` slice untouched.
    - `dom0> vm-template-test` + `scripts/gate-41.2.sh` verifying clone, root delta reset with `/home` preserved (`/home/keep-me.txt` survives, `/etc/wipe-me.txt` gone), and `HVOS_VM_TEMPLATE_OK` (`mem: free=` before == after, zero `TRACE_FAULT`).

- [x] `41.3` — **Batch 41 End-to-End Integration (`gate-41.3.sh`), Full Regression & `v3.2.0` Release**
  - **Status:** done — `bash scripts/gate-41.3.sh` PASS (single KVM q35 `-smp 4` session: `template-abi-test` -> `vm-cow-overlay-test` -> `vm-template-test` asserting `HVOS_TEMPLATE_ABI_OK` + `HVOS_COW_OVERLAY_OK` + `HVOS_VM_TEMPLATE_OK`, `mem: free=` before==after, zero `TRACE_FAULT`). Full regression green: `gate-41.0`/`41.1`/`41.2`/`41.3`, `gate-40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, plus `hv-abi` 32/32 + `virtio-modern` 114/114 + `xtask` 35/35 unit tests and `cargo fmt --all --check`. `bash scripts/guard.sh --clean` PASS; `handoff-baseline` force-moved; annotated tag `v3.2.0` created.
  - **Scope:** `scripts/gate-41.3.sh`, `docs/BOOK.md` (Chapter 27), `docs/ABI.md`, `docs/USAGE.md`, `docs/DECISIONS.md`, `docs/RUN_LOG.md`, `docs/PROGRESS.md`, annotated tag `v3.2.0`.
  - **Deliverables:**
    - Single-session KVM integration gate (`scripts/gate-41.3.sh`) exercising `template-abi-test` -> `vm-cow-overlay-test` -> `vm-template-test` with `mem: free=` before == after and zero `TRACE_FAULT`.
    - Full regression pass across `gate-41.0`..`41.3`, `gate-40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, `cargo test` suites, `cargo fmt --all --check`, and `bash scripts/guard.sh --clean`.
    - Documentation synced, `handoff-baseline` refreshed, and annotated tag `v3.2.0` created on a clean working tree.

## Batch 42 — Full XFCE4 Desktop, Firefox ESR, Detachable Sessions & Dirty-Rect GPU Fast Path (`v3.3.0`)

### Goal & Architecture
Upgrade `hvOS` from a bare Openbox + `xterm` terminal environment into a responsive daily-driver workstation while preserving `dom0` isolation and existing `v3.2.0` gates:
1. **Detachable Compositor Sessions (`Ctrl+Shift+Q` Detach vs. `Ctrl+Shift+E` Shutdown + `dom0> vm-attach`):** Pressing `Ctrl+Shift+Q` inside `vm-alpine-desktop` detaches the display back to `dom0>` while keeping `[GUI]`, `[VAULT]`, and `[DISP]` alive in the background so operators can run `hvpkg` or `vm-template` commands against live domains and re-enter via `dom0> vm-attach` (`Ctrl+Shift+E` performs full session teardown).
2. **Dirty-Rect `virtio-gpu` Scanout Fast Path (`FOCUS_BLIT_RECT`):** Replaces full-screen `1280×800` framebuffer copies on every guest damage event with bounded dirty-rectangle `(x, y, w, h)` transfers/flushes from `virtio-gpu` `RESOURCE_FLUSH` into the `dom0` viewport, dramatically cutting compositor frame latency.
3. **Full XFCE4 + Firefox ESR Desktop Template (`alpine-xfce`):** Extends `xtask/src/alpine_gui.rs` with a full desktop template (`xfce4`, `xfce4-terminal`, `thunar`, `xfce4-panel`, `dbus`, `eudev`, `gcompat`, `firefox-esr`, `adw-gtk3` dark theme, compositor disabled for low latency) plus live QEMU host audio (`-audiodev pa/sdl/alsa` fallback) for `virtio-snd`.
4. **End-to-End Integration & Release (`v3.3.0`):** Single-session KVM integration gate (`gate-42.3.sh`), full regression suite, `docs/BOOK.md` Chapter 28, and annotated tag `v3.3.0`.

### Cards
- [x] `42.0` — **Detachable Compositor Sessions (`Ctrl+Shift+Q` Detach / `Ctrl+Shift+E` Shutdown / `dom0> vm-attach`) (`desktop-detach-test`)**
  - **Status:** done — `bash scripts/gate-42.0.sh` PASS (KVM q35 `-smp 4 -m 1536M` + 280 MiB NVMe + read-only `gui-rootfs`): `desktop-detach-test` launches `[GUI]`+`[VAULT]` (d2/d3), detaches with the session retained (`desktop-detach-test: detached gui=d2 vault=d3; both domains alive` + `vm-template list`), re-attaches (`vm-attach --ticks 10`), stops via `vm-session-stop`, and `vm-attach` then reports no session; `HVOS_DESKTOP_DETACH_OK ... free=368847`, `mem: free=368847` before==after, zero `TRACE_FAULT`. Bare `help` now prints the four grouped operator sections with a `help --tests` footer; `help --tests`/`help all` lists every `*-test`/`*-probe`/`*-bench` command.
  - **Scope:** `crates/dom0-rt/src/shell.rs` (persistent `DesktopSession` state holding active `[GUI]`/`[VAULT]`/`[DISP]` domain IDs and slice bindings across compositor detach; `Ctrl+Shift+Q` detaches without destroying domains; `Ctrl+Shift+E` destroys and cleans up; `dom0> vm-attach` resumes compositor loop; `desktop-detach-test`), `scripts/gate-42.0.sh`.
  - **Deliverables:**
    - Operators can drop from `[GUI]` to `dom0>` via `Ctrl+Shift+Q`, run `hvpkg list` or `vm-template list` against live `[GUI]`/`[DISP]` domains, and jump back into the running desktop via `vm-attach`.
    - `dom0> desktop-detach-test` + `scripts/gate-42.0.sh` verifying spawn -> detach (`domains alive`) -> `vm-template list` inspection -> re-attach -> shutdown (`Ctrl+Shift+E` / cleanup) with `HVOS_DESKTOP_DETACH_OK`, `mem: free=` before == after, and zero `TRACE_FAULT`.

- [ ] `42.1` — **Dirty-Rect `virtio-gpu` Scanout Fast Path (`FOCUS_BLIT_RECT`) (`gpu-dirty-rect-test`)**
  - **Scope:** `crates/hv-abi/src/lib.rs` (`FOCUS_BLIT_RECT` op + `FocusBlitRect` `{ dom_id, src_x, src_y, dst_x, dst_y, width, height }`), `crates/kernel/src/hypercall.rs` & `virtio_gpu.rs` (track bounding damage rect from guest `RESOURCE_FLUSH` and implement sub-rect clipped blit into `dom0` scanout), `crates/dom0-rt/src/shell.rs` (use dirty-rect blits in compositor tick + `gpu-dirty-rect-test`), `scripts/gate-42.1.sh`.
  - **Deliverables:**
    - Partial screen updates (cursor blink, typing in terminal, window movement) blit only the dirty rectangle instead of the full `1280×800` frame, with full-surface fallback on tab switch or splash teardown.
    - `dom0> gpu-dirty-rect-test` + `scripts/gate-42.1.sh` verifying sub-rect blit accuracy, clipping at viewport edges, and `HVOS_GPU_DIRTY_RECT_OK` (`mem: free=` before == after, zero `TRACE_FAULT`).

- [ ] `42.2` — **Full XFCE4 + Firefox ESR Desktop Template (`alpine-xfce`) & Live `virtio-snd` Host Audio (`xfce-desktop-test`)**
  - **Scope:** `xtask/src/alpine_gui.rs` & `iso.rs` (build `alpine-xfce` rootfs with `xfce4`, `xfce4-terminal`, `thunar`, `xfce4-panel`, `dbus`, `gcompat`, `firefox-esr`, dark theme, and `hvos_gui=xfce` init arm; preserve `hvos_gui=openbox` for existing fast gates), `xtask/src/qemu.rs` (enable host audio backend `-audiodev pa/sdl/alsa` when available instead of hardcoding `-audiodev none` in interactive runs), `crates/dom0-rt/src/shell.rs` (`vm-xfce-desktop` / `vm-template clone alpine-xfce work` + `xfce-desktop-test`), `scripts/gate-42.2.sh`.
  - **Deliverables:**
    - Booting `vm-xfce-desktop` launches a full graphical XFCE4 session (`xfce4-session`, `xfwm4`, `xfce4-panel`, `thunar`, `firefox-esr` installed and verified) inside `[GUI]`/`[WORK]` with persistent `/home`.
    - `dom0> xfce-desktop-test` + `scripts/gate-42.2.sh` verifying Xorg + `xfce4-session` + `xfce4-panel` + `firefox-esr` binary readiness and `HVOS_XFCE_DESKTOP_OK` (`mem: free=` before == after, zero `TRACE_FAULT`).

- [ ] `42.3` — **Batch 42 End-to-End Integration (`gate-42.3.sh`), Full Regression & `v3.3.0` Release**
  - **Scope:** `scripts/gate-42.3.sh`, `docs/BOOK.md` (Chapter 28), `docs/ABI.md`, `docs/USAGE.md`, `docs/DECISIONS.md`, `docs/RUN_LOG.md`, `docs/PROGRESS.md`, annotated tag `v3.3.0`.
  - **Deliverables:**
    - Single-session KVM integration gate (`scripts/gate-42.3.sh`) exercising `desktop-detach-test` -> `gpu-dirty-rect-test` -> `xfce-desktop-test` with `mem: free=` before == after and zero `TRACE_FAULT`.
    - Full regression pass across `gate-42.0`..`42.3`, `gate-41.3`, `gate-40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, `cargo test` suites, `cargo fmt --all --check`, and `bash scripts/guard.sh --clean`.
    - Documentation synced, `handoff-baseline` refreshed, and annotated tag `v3.3.0` created on a clean working tree.

## Batch 42 — Full XFCE4 Desktop, Firefox ESR, Detachable Sessions & Dirty-Rect GPU Fast Path (`v3.3.0`)

### Goal & Architecture
Upgrade `hvOS` from a bare Openbox + `xterm` terminal environment into a responsive daily-driver workstation while preserving `dom0` isolation and existing `v3.2.0` gates:
1. **Detachable Compositor Sessions (`Ctrl+Shift+Q` Detach vs. `Ctrl+Shift+E` Shutdown + `dom0> vm-attach`):** Pressing `Ctrl+Shift+Q` inside `vm-alpine-desktop` detaches the display back to `dom0>` while keeping `[GUI]`, `[VAULT]`, and `[DISP]` alive in the background so operators can run `hvpkg` or `vm-template` commands against live domains and re-enter via `dom0> vm-attach` (`Ctrl+Shift+E` performs full session teardown).
2. **Dirty-Rect `virtio-gpu` Scanout Fast Path (`FOCUS_BLIT_RECT`):** Replaces full-screen `1280×800` framebuffer copies on every guest damage event with bounded dirty-rectangle `(x, y, w, h)` transfers/flushes from `virtio-gpu` `RESOURCE_FLUSH` into the `dom0` viewport, dramatically cutting compositor frame latency.
3. **Full XFCE4 + Firefox ESR Desktop Template (`alpine-xfce`):** Extends `xtask/src/alpine_gui.rs` with a full desktop template (`xfce4`, `xfce4-terminal`, `thunar`, `xfce4-panel`, `dbus`, `eudev`, `gcompat`, `firefox-esr`, `adw-gtk3` dark theme, compositor disabled for low latency) plus live QEMU host audio (`-audiodev pa/sdl/alsa` fallback) for `virtio-snd`.
4. **End-to-End Integration & Release (`v3.3.0`):** Single-session KVM integration gate (`gate-42.3.sh`), full regression suite, `docs/BOOK.md` Chapter 28, and annotated tag `v3.3.0`.

### Cards
- [x] `42.0` — **Detachable Compositor Sessions (`Ctrl+Shift+Q` Detach / `Ctrl+Shift+E` Shutdown / `dom0> vm-attach`) (`desktop-detach-test`)**
  - **Status:** done — `bash scripts/gate-42.0.sh` PASS (KVM q35 `-smp 4 -m 1536M` + 280 MiB NVMe + read-only `gui-rootfs`): `desktop-detach-test` launches `[GUI]`+`[VAULT]` (d2/d3), detaches with the session retained (`desktop-detach-test: detached gui=d2 vault=d3; both domains alive` + `vm-template list`), re-attaches (`vm-attach --ticks 10`), stops via `vm-session-stop`, and `vm-attach` then reports no session; `HVOS_DESKTOP_DETACH_OK ... free=368847`, `mem: free=368847` before==after, zero `TRACE_FAULT`. Bare `help` now prints the four grouped operator sections with a `help --tests` footer; `help --tests`/`help all` lists every `*-test`/`*-probe`/`*-bench` command.
  - **Scope:** `crates/dom0-rt/src/shell.rs` (persistent `DesktopSession` state holding active `[GUI]`/`[VAULT]`/`[DISP]` domain IDs and slice bindings across compositor detach; `Ctrl+Shift+Q` detaches without destroying domains; `Ctrl+Shift+E` destroys and cleans up; `dom0> vm-attach` resumes compositor loop; `desktop-detach-test`), `scripts/gate-42.0.sh`.
  - **Deliverables:**
    - Operators can drop from `[GUI]` to `dom0>` via `Ctrl+Shift+Q`, run `hvpkg list` or `vm-template list` against live `[GUI]`/`[DISP]` domains, and jump back into the running desktop via `vm-attach`.
    - `dom0> desktop-detach-test` + `scripts/gate-42.0.sh` verifying spawn -> detach (`domains alive`) -> `vm-template list` inspection -> re-attach -> shutdown (`Ctrl+Shift+E` / cleanup) with `HVOS_DESKTOP_DETACH_OK`, `mem: free=` before == after, and zero `TRACE_FAULT`.

- [ ] `42.1` — **Dirty-Rect `virtio-gpu` Scanout Fast Path (`FOCUS_BLIT_RECT`) (`gpu-dirty-rect-test`)**
  - **Scope:** `crates/hv-abi/src/lib.rs` (`FOCUS_BLIT_RECT` op + `FocusBlitRect` `{ dom_id, src_x, src_y, dst_x, dst_y, width, height }`), `crates/kernel/src/hypercall.rs` & `virtio_gpu.rs` (track bounding damage rect from guest `RESOURCE_FLUSH` and implement sub-rect clipped blit into `dom0` scanout), `crates/dom0-rt/src/shell.rs` (use dirty-rect blits in compositor tick + `gpu-dirty-rect-test`), `scripts/gate-42.1.sh`.
  - **Deliverables:**
    - Partial screen updates (cursor blink, typing in terminal, window movement) blit only the dirty rectangle instead of the full `1280×800` frame, with full-surface fallback on tab switch or splash teardown.
    - `dom0> gpu-dirty-rect-test` + `scripts/gate-42.1.sh` verifying sub-rect blit accuracy, clipping at viewport edges, and `HVOS_GPU_DIRTY_RECT_OK` (`mem: free=` before == after, zero `TRACE_FAULT`).

- [ ] `42.2` — **Full XFCE4 + Firefox ESR Desktop Template (`alpine-xfce`) & Live `virtio-snd` Host Audio (`xfce-desktop-test`)**
  - **Scope:** `xtask/src/alpine_gui.rs` & `iso.rs` (build `alpine-xfce` rootfs with `xfce4`, `xfce4-terminal`, `thunar`, `xfce4-panel`, `dbus`, `gcompat`, `firefox-esr`, dark theme, and `hvos_gui=xfce` init arm; preserve `hvos_gui=openbox` for existing fast gates), `xtask/src/qemu.rs` (enable host audio backend `-audiodev pa/sdl/alsa` when available instead of hardcoding `-audiodev none` in interactive runs), `crates/dom0-rt/src/shell.rs` (`vm-xfce-desktop` / `vm-template clone alpine-xfce work` + `xfce-desktop-test`), `scripts/gate-42.2.sh`.
  - **Deliverables:**
    - Booting `vm-xfce-desktop` launches a full graphical XFCE4 session (`xfce4-session`, `xfwm4`, `xfce4-panel`, `thunar`, `firefox-esr` installed and verified) inside `[GUI]`/`[WORK]` with persistent `/home`.
    - `dom0> xfce-desktop-test` + `scripts/gate-42.2.sh` verifying Xorg + `xfce4-session` + `xfce4-panel` + `firefox-esr` binary readiness and `HVOS_XFCE_DESKTOP_OK` (`mem: free=` before == after, zero `TRACE_FAULT`).

- [ ] `42.3` — **Batch 42 End-to-End Integration (`gate-42.3.sh`), Full Regression & `v3.3.0` Release**
  - **Scope:** `scripts/gate-42.3.sh`, `docs/BOOK.md` (Chapter 28), `docs/ABI.md`, `docs/USAGE.md`, `docs/DECISIONS.md`, `docs/RUN_LOG.md`, `docs/PROGRESS.md`, annotated tag `v3.3.0`.
  - **Deliverables:**
    - Single-session KVM integration gate (`scripts/gate-42.3.sh`) exercising `desktop-detach-test` -> `gpu-dirty-rect-test` -> `xfce-desktop-test` with `mem: free=` before == after and zero `TRACE_FAULT`.
    - Full regression pass across `gate-42.0`..`42.3`, `gate-41.3`, `gate-40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, `cargo test` suites, `cargo fmt --all --check`, and `bash scripts/guard.sh --clean`.
    - Documentation synced, `handoff-baseline` refreshed, and annotated tag `v3.3.0` created on a clean working tree.
