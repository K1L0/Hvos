# Building hvOS: A Bare-Metal Type-1 AMD SVM Hypervisor in Rust

---

## Preface

hvOS `v3.7.0` is a bare-metal `x86_64` Type-1 hypervisor written in Rust (`#![no_std]`, `x86_64-unknown-none`) targeting AMD-V (SVM + Nested Page Tables). Built incrementally across 47 milestone batches (Batches 0–47) under strict verification gates, it boots via Limine, brings up SMP Application Processors (`INIT-SIPI-SIPI`), isolates a privileged `dom0` control domain (`crates/dom0-rt`) and an unprivileged `sys-net` driver domain (`CAP_NET_DRV` + `hvchan` SPSC packet rings), and runs multi-vCPU Alpine Linux (`nproc == 2`), real `Xorg :0` + `Openbox` (`CyberDruid` theme + root menu + pre-warmed fontconfig) + `xterm` + `PCManFM` (`2 vCPUs`, `256 MiB` `[GUI]` with persistent `/home` on NVMe), real playable `fbDOOM` (`freedoom1.wad`) with live ALSA SFX audio, and `term-rootfs` containers concurrently across physical cores via zero-RAM-overhead read-only `/dev/vdb` `gui-rootfs.ext4` overlay mounts, Qubes-style capability compartmentalization (`DomCaps`, `sec-audit`, `dom0`-mediated clipboard with `Ctrl+Shift+V` policy-gated paste, default-deny `qrexec` `vm-copy` / `hvos.OpenInDispVM`), a browser-style Cyber-Druid `32px` HUD multi-tab compositor with dirty-rect `virtio-gpu` scanout blits, `Ctrl+N` / `[+ TAB]` launcher overlay, lock-free xAPIC `EOI`/`TPR` & `RDTSC` VMEXIT fast-paths, paravirtualized VirtIO 1.0 PCI devices (`virtio-snd` PCM audio -> focus-isolated host Intel AC97 DMA mixer), L2/L3 NAT virtual switching with RFC 2131 DHCPv4 over bare-metal PCIe Intel `e1000e` (`8086:10D3`) or QEMU SLIRP, and bare-metal PCIe NVMe persistence. Batch 36 (`v2.7.0`) adds a lock-free per-CPU flight recorder (`hv-trace`), `virtio-snd` TX ring backpressure with sample-drop semantics, `fbDOOM` 25-second sustained-playback stability, and a multi-tab torture gate (`vm-torture-test`) exercising 20 rapid focus cycles and 5× close/reopen cycles with zero `TRACE_FAULT` events and zero frame leaks. Batch 37 (`v2.8.0`) adds a hypervisor-gated cross-domain clipboard (`Hc::DomClipboardOp = 47`) with a trust-zone ACL matrix and single-use latch/paste semantics, a `dom0` hotkey broker (`Ctrl+Shift+C`/`Ctrl+Shift+V`/`Ctrl+Shift+X`) with zero-on-consume memory hygiene, and a chunked inter-VM file diode (`Hc::DomFileDiodeOp = 48`) with path sanitization and SHA-256 verification, all under a full Batches 32–37 regression suite with zero leaked physical frames and zero `TRACE_FAULT` entries. Batch 38 (`v2.9.0`) adds kernel VM snapshots (`Hc::DomSnapshotOp = 49`, `TRACE_SNAPSHOT = 10`) with a SHA-256-verified `HVSNAP01` `dom0` checkpoint/restore store (`vm-save`/`vm-restore`/`vm-snapshots`), NPT write-protect dirty-page tracking (`SnapDirtyArm`/`SnapDirtySync`) for incremental live migration (`vm-migrate-test`), and workstation UX polish (bare `vm-alpine-desktop` defaults to the Xorg/Openbox GUI workstation, `dom0` boot-splash + hotkey-hint HUD, and closing the `[DISP]` tab returns focus to `[GUI]`), all under a full Batches 33–38 regression suite with zero leaked physical frames and zero `TRACE_FAULT` entries. Batch 39 (`v3.0.0`) adds the `hvpkg` package-and-template bundle manager (`Hc::DomPkgOp = 50`, `PkgHeader`/`PkgInfo`/`PkgAudit`, `TRACE_PKG = 11`): a `dom0> hvpkg` CLI (`search`/`list`/`install`/`rollback` and offline `persist0` `cache`/`promote`) with an automatic pre-install `HVSNAP01` checkpoint, SHA-256-verified manifests, File-Diode payload staging, an `HttpResponder` `/pkg` repository, and Qubes-style `[DISP]`→`[WORK]` sandbox promotion — plus the `Ctrl+N` `[+ TAB]` launcher `[4] Disp` now opens a clean ephemeral Alpine/Openbox `[DISP]` desktop (`xterm` + `PCManFM`) instead of `fbDOOM`, all under a full Batches 33–39 regression suite with zero leaked frames and zero `TRACE_FAULT` entries. Batch 40 (`v3.1.0`) completes the package story end-to-end: a host `cargo xtask pack-hvpkg` bundle builder (deterministic `PKG_FMT_TAR_GZ` overlays or `PKG_FMT_APK` wrappers with `PKG_FLAG_RUN_HOOK` post-install hooks), multi-chunk File-Diode streaming into an extended `persist0` offline cache, a guest `/sbin/hvpkg-agent` unpacker that re-verifies the `HVPKG01` SHA-256 inside the guest and installs `.apk` bundles offline, and a pre-built daily-driver catalog (`htop`/`curl`/`nano`/`tmux`) served by `HttpResponder` `/pkg/index` + `/pkg/<name>-<ver>.hvpkg` and installable offline via `hvpkg cache --all` / `hvpkg install --offline`, all under a full Batches 33–40 regression suite with zero leaked frames and zero `TRACE_FAULT` entries. Batch 41 (`v3.2.0`) introduces Qubes-OS-style TemplateVM copy-on-write overlays: immutable OS templates (`alpine-gui`/`alpine-base`) shared read-only across `[WORK]`/`[VAULT]`/`[DISP]` AppVMs via guest `overlayfs` (lowerdir = read-only Alpine rootfs, upperdir/workdir on a per-zone `persist0` CoW slice for `TEMPLATE_COW_PERSIST` or `tmpfs` for `TEMPLATE_COW_VOLATILE`), a per-zone persistent `/home` slice insulated from root-delta resets, and a `dom0> vm-template` CLI (`list`/`clone`/`reset-cow`) driven by the new `Hc::DomTemplateOp = 51` hypercall (`TRACE_TEMPLATE = 12`) plus two slice-backed `virtio-blk` devices — all under a full Batches 33–41 regression suite with zero leaked frames and zero `TRACE_FAULT` entries. Batch 42 (`v3.3.0`) turns hvOS into a daily-driver workstation: detachable compositor sessions (`Ctrl+Shift+Q` drops to `dom0>` with `[GUI]`/`[VAULT]`/`[DISP]` still alive, `dom0> vm-attach` resumes, `Ctrl+Shift+E` / `vm-session-stop` tears down), a bounded dirty-rect `virtio-gpu` scanout fast path (`FOCUS_BLIT_RECT` / `FOCUS_TAKE_DIRTY_RECT` blit only the changed `(x, y, w, h)` rectangle instead of the full `1280×800` framebuffer), a full XFCE4 + Firefox ESR desktop template (`alpine-xfce`, `xfce4-session`/`xfwm4`/`xfce4-panel`/`thunar`/`xfce4-terminal`/`firefox-esr`, dark `adw-gtk3` theme, compositing off for low latency) with live host audio (`pa`/`pipewire`/`sdl`/`alsa` probe) for `virtio-snd`, and a single-session KVM end-to-end gate (`gate-42.3.sh`) covering all three under a full Batches 33–42 regression suite with zero leaked frames and zero `TRACE_FAULT` entries. Batch 43 (`v3.4.0`) adds the performance fast path and Qubes-style network compartments: a calibrated invariant guest TSC clocksource (`tsc=reliable clocksource=tsc`, RDTSC-derived timers) with AP-dispatched `DomSmpRun` compositor pacing that cuts idle CPU 0 VM-exits ~86×, an unprivileged default-deny per-zone `sys-firewall` egress compartment with `fw-rule` CLI and `sec-audit` denial logging, an unprivileged `sys-vpn` ProxyVM with RFC 8439 ChaCha20-Poly1305 + WireGuard-style framing and a fail-closed kill-switch that drops and audits cleartext egress (`vpn-deny`) while `AppVM -> sys-vpn -> sys-firewall -> sys-net` is enforced and `[VAULT]` stays air-gapped, all verified together by `scripts/gate-43.3.sh` under a full Batches 38–43 regression suite with zero leaked frames and zero `TRACE_FAULT` entries. Batch 44 (`v3.5.0`) adds a `debian-13` (`trixie`, `glibc 2.41`) TemplateVM, an isolated `sys-usb` USB passthrough compartment (`Hc::DomUsbOp = 52`) with trust-zone ACLs, ChaCha20-Poly1305 at-rest encryption for `persist0` slices (`crypt-unlock`/`crypt-lock`), and graceful ACPI `S5` `poweroff`. Batch 45 (`v3.6.0`) wires live desktop internet egress with CMOS RTC wall-clock sync (`hv_abi::rtc`), focus-isolated `virtio-snd` ALSA desktop/Doom audio (`AUDIO_MIX_OP = 16`), interactive top-bar compartment badges and clickable controls (`NET`/`FW`/`VPN`/`USB`/`CRYPT`/`SND`), and real authenticated ChaCha20-Poly1305 WireGuard UDP peer egress (`vm-wg-debian-test`) with dual `gui0`/`deb0` template drives. Batch 46 polishes daily-driver responsiveness (bounded `sysnet_budget` tail, `HLT` yield, `Gpu2d::coalesce_flush`, `SNAT_FLOWS = 128`, `0x0191_0000` staging GPA, Firefox tmpfs profile/NSS/fonts, `HVOS_AUDIO` fallback, and `crypt-format`). Batch 47 (`v3.7.0`, Practical Multicore v1) splits the coarse per-domain device lock into per-device locks with runtime lock-order enforcement and RAII interrupt-safe host-FB blits, introduces static asymmetric core partitioning (Core 0 = `dom0`, Core 1 = `sys-*` services, Cores 2+ = guest vCPUs with zero migration and deterministic `< 4`-core fallbacks), and decouples `dom0`'s compositor loop from Core 1 service-domain slices via a non-blocking async `hvchan` pump verified by `scripts/gate-47.0.sh`.

```
+-------------------------------------------------------------------------+
|              Host Hardware / QEMU-KVM (-M q35 -smp 4 -m 1536M)          |
| AMD SVM (BSP+APs, HSAVE, ASIDs) | Limine FB | i8042 | NVMe | e1000e|AC97|
| + Read-Only gui-rootfs.ext4 (512 MiB virtio-blk, VIRTIO_BLK_F_RO)       |
+---------------------------------+-----------+-------+------+------------+
                                  |           |       |      | (host_*)
+---------------------------------v-----------v-------v------v------------+
|                   hvOS Bare-Metal Kernel (Ring 0 / Host)                |
|  GDT/TSS/IST | Bitmap PMM | Kernel Heap | DOM_DEV_LOCKS | SMP_VCPU_QUEUE|
|  Fast-Path xAPIC EOI/TPR & RDTSC | Dirty-Rect Gpu2d | 32px Cyber-Druid  |
|  DomCaps + SecAudit | vPCI (00:00..08) | VirtioSnd + AC97 host_audio    |
+------------------------------------+------------------------------------+
                                     | VMMCALL (Hc 0..=50)
     +-------------------------------+-------------------------------+
     |                               |                               |
+----v------------------------+ +----v------------------+ +----------v----+
|     dom0 (Domain 1, 32 MiB) | | sys-net (CAP_NET_DRV) | | domU Tabs d2+ |
| hvsh | NetSwitch L2/L3 NAT  | | Grant-backed hvchan   | | GUI (2vCPU,   |
| TabManager + CyberDruid HUD | | SPSC RX/TX Rings      | |  Xorg, /home) |
| HidBridge + [+ TAB] Launcher| | RFC 2131 DhcpClient   | | VAULT (64 MiB)|
| GlobalClipboard + RpcPolicy | | Crash-Isolated Restart| | DISP (Openbox) |
+-----------------------------+ +-----------------------+ +---------------+
```

---

## Chapter 1: Booting Bare-Metal x86_64 with Limine, GDT/IDT/IST, and Physical Frame Allocation

### 1.1 Limine Handshake & Boot Stack
hvOS boots via the **Limine v11.x** protocol (`limine` crate `0.6.5`, base revision 6). At entry (`0xffffffff80000000`), the kernel requests:
- `HhdmRequest`: Higher-Half Direct Map offset (`0xffff800000000000`), allowing O(1) translation between host physical addresses (HPAs) and virtual addresses (`HPA + hhdm`).
- `MemmapRequest`: E820-style physical memory map (`~112k` free 4 KiB frames under QEMU `-m 512M`).
- `RsdpRequest`: ACPI RSDP pointer (normalized with `+ hhdm` when base revision returns a physical address).
- `ModulesRequest` (`dom0` feature): loads `boot/dom0.elf` into memory.
- `FramebufferRequest`: linear host framebuffer (`1280x800` or `1920x1080`) for the compositor.
- `StackSizeRequest`: requests a **256 KiB** boot stack (the default 64 KiB overflowed once `Domain` gained the 16–32 KiB dirty-sector bitset).

### 1.2 GDT, TSS, and IDT with IST
`crates/arch-x86_64` configures a 64-bit GDT, Task State Segment (TSS), and Interrupt Descriptor Table (IDT):
- `#BP` (opt-in `selftest-bp`), `#UD` (`selftest-ud`), and `#DF` (`selftest-df`) handlers are installed.
- Double Fault (`#DF`) uses an **Interrupt Stack Table (IST)** entry so stack overflows in Ring 0 switch cleanly to a dedicated IST stack rather than triple-faulting.
- Serial I/O (`COM1`, `0x3F8`) initializes with `FCR = 0x01` (enabling the FIFO without clearing pre-queued scripted QEMU `--input` bytes).

### 1.3 Bitmap PMM & Kernel Heap
Pure allocation logic lives in the host-testable `crates/mm` crate:
- `BitmapFrameAllocator::new(&'a mut [u64])` manages 4 KiB physical frames using a static `[u64; 131072]` bitmap before heap initialization.
- Supports both single-frame and **contiguous multi-frame** allocation (`alloc_contiguous` / `free_contiguous`), which is essential for DMA rings and guest RAM extents.
- `mem3::Recorder` tracks every frame and contiguous block allocated on behalf of a domain so `Domain::destroy()` returns the exact `mem: free=` count to baseline with zero leaks.

---

## Chapter 2: AMD SVM (AMD-V), VMCB State, and Nested Page Tables (NPT)

### 2.1 SVM Enablement & Host Save Area
On AMD hosts, `crates/arch-x86_64/src/svm` probes `CPUID` for `SVM`, `NRIPs`, `NPT`, and `ASID` support, sets `EFER.SVME` (`0xD00 -> 0x1D00`), and programs `VM_HSAVE_PA` (`0x900000`) for host state save/restore across `VMRUN` / `#VMEXIT`.

### 2.2 VMCB Layout (`crates/svm-defs`)
The 4 KiB Virtual Machine Control Block (VMCB) is pinned by host layout tests (`crates/svm-defs/tests/layout.rs`):
- **Control Area**: intercept vectors (`W3_CPUID`, `W3_VINTR = 1 << 4`, `EXIT_INTR = 0x60`, `EXIT_VINTR = 0x64`, `EXIT_CPUID = 0x72`, `EXIT_HLT = 0x78`, `EXIT_IOIO`, `EXIT_MSR`, `EXIT_NPF`, `EXIT_SHUTDOWN`), `ASID`, `N_CR3` (NPT root), `INT_CTL` (`0x60`, `V_INTR_MASKING`), `INT_VECTOR` (`0x64`), `INT_STATE` (`0x68`), and `EVENTINJ`.
- **Save Area**: 64-bit flat guest segments (`CS`/`DS`/`ES`/`SS`), `CR0`/`CR3`/`CR4`/`EFER`, `RIP`/`RSP`/`RFLAGS`, and `STAR`/`LSTAR`/`CSTAR`/`SFMASK`/`FS_BASE`/`GS_BASE`/`KERNEL_GS_BASE`.
- **Host FPU/XSAVE**: `sched.rs` wraps each guest slice with `Domain::fpu_load` / `fpu_save` (`XSAVE` or `FXSAVE`) and validates guest `XSETBV` (`x87 | SSE | AVX`).

### 2.3 Nested Page Tables (`crates/npt` & `crates/gmem`)
- `crates/npt` builds 4-level AMD Nested Page Tables (PML4 -> PDPT -> PD -> PT) translating Guest Physical Addresses (GPAs) to HPAs (`N_CR3`).
- `crates/gmem` provides `Extents` and bounds-checked `copy_to_guest` / `copy_from_guest`, rejecting host-address overflows and unmapped GPAs before touching memory.
- MMIO windows (`0xFEE0_0000` vLAPIC, `0xFEC0_0000` IOAPIC, `0xFE00_0000+` VirtIO BAR4) are intentionally left unmapped in NPT so guest accesses trigger `EXIT_NPF`, which `sched.rs` decodes and emulates.

---

## Chapter 3: Privilege Separation (`dom0`), Hypercall ABI (`Hc`), Grant Tables, and Event Channels

### 3.1 `dom0` Control Domain vs. `domU` Guests
Domain 1 (`dom0`) is a privileged Ring-0/CPL-0 guest loaded from `boot/dom0.elf` (`crates/dom0-rt`) with 32 MiB RAM (`8192` frames). Unprivileged `domU` domains (`id >= 2`) cannot invoke privileged hypercalls (`Perm = -1`) or access host hardware.

```
dom0 GPA Map (32 MiB contiguous, 0x0000_0000 .. 0x0200_0000)
+-----------------------------------------------------------------------+
| 0x0001_0000 | dom0-rt ELF (.text / .rodata with embedded guest imgs)  |
| 0x0191_0000 | Staging buffers (SysInfo, DomCreate, LinuxLoadReq, ...) |
| 0x0191_9000 | DIRTYMAP_GPA (32 KiB dirty-sector bitmap)               |
| 0x0192_1000 | SECTOR_A_GPA / SECTOR_B_GPA (512-byte sector buffers)   |
| 0x01FF_0000 | dom0 stack top                                          |
+-------------+---------------------------------------------------------+
| 0x0200_0000 | FOREIGN_GPA (mapped grant pages from domU domains)      |
+-----------------------------------------------------------------------+
```

### 3.2 Hypercall ABI (`crates/hv-abi`)
Guests invoke hypercalls via `VMMCALL` at CPL 0 (`RAX` = number; `RDI, RSI, RDX, R10, R8` = args; `RAX` = result or negative `Errno`). CPL != 0 injects `#GP(0)`.

| Range | Hypercalls | Privilege | Purpose |
|---|---|---|---|
| `0..=4` | `Version`, `ConsoleWrite`, `ConsoleRead`, `SchedYield`, `SysInfo` | Any | Console I/O, yield, ABI/CPU/mem info |
| `16..=21` | `DomCreate`, `DomBuild`, `DomUnpause`, `DomPause`, `DomDestroy`, `DomList` | `dom0` | Domain lifecycle & scheduling |
| `22..=25` | `GrantOffer`, `GrantMap`, `GrantUnmap`, `GrantRevoke` | Any | Cross-domain shared memory pages |
| `27..=29` | `EventBind`, `EventSend`, `VirqInject` | Bind/Send: Any; Inject: `dom0` | Inter-domain virtual IRQ signaling |
| `30..=32` | `DomLoadLinux`, `Shutdown`, `DomConsoleInput` | Load/Input: `dom0`; Shutdown: Any | Linux boot & COM1 RX injection |
| `33..=35` | `DomSetViewport`, `DomSetFocus`, `DomSendInput` | `dom0` | Compositor layout, focus, HID input |
| `36..=37` | `DomNetIo`, `HostNetIo` | `dom0` | Guest `virtio-net` & host SLIRP NIC |
| `38..=39` | `HostBlkIo`, `DomSetDisk` | `dom0` | Host `virtio-blk` & persistent disk slots |
| `40` | `DomGpuMode` | `dom0` | Per-domain `virtio-gpu` scanout size |
| `41..=46` | `SmpInfo`, `DomSmpRun`, `DomSetCaps`, `DomClipboard`, `DomFileXfer`, `DomSetVcpus` | `dom0` | Host SMP info, AP scheduling, caps/audit, clipboard/qrexec, guest vCPU table |

### 3.3 Grant Tables (`hvchan`) & Event Channels
- `GrantOffer(gpa, flags)` publishes a 4 KiB page; `GrantMap` maps it into another domain's NPT outside its RAM (`FOREIGN_GPA`), tracked in `allocs` and reclaimed (`grant::reclaim_tables`) on unmap/destroy.
- `crates/hvchan` implements a lock-free SPSC ring channel (`2 x 1984`-byte rings in one 4 KiB page) for `echo-svc` and `irq-echo`.
- `EventBind(peer, vector)` creates a directed signaling port; `EventSend` sets the peer's pending vector and wakes it from `HLT`.

---

## Chapter 4: Virtual Interrupts (`vLAPIC`, `IOAPIC`, `8259A PIC`) and ACPI Table Synthesis

### 4.1 Preemptive Scheduling & `V_IRQ` Delivery
- The host LAPIC timer (vector `0x20`) preempts spinning guests via `EXIT_INTR` (`0x60`), keeping `IF=1` around `VMRUN` with `V_INTR_MASKING` enabled. `DomUnpause` grants a budget of `16` preempted slices per call.
- `Domain::raise_virq` stores a single `pending_virq` plus an 8-entry `virq_backlog` (preventing lost block/timer completions on large reads). `sched::prepare_virq` injects via `EVENTINJ` when `RFLAGS.IF=1` and no interrupt shadow exists, or arms `V_IRQ` + `W3_VINTR` otherwise.

### 4.2 Emulated `vLAPIC`, `IOAPIC`, `8259A PIC`, and Timers
- **`crates/vlapic`**: Traps `0xFEE0_0000..=0xFEE0_0FFF` via `#NPF`, decoding 32-bit `mov` accesses (`ID`, `VERSION`, `TPR`, `EOI`, `SVR`, `LVT`, `ICR`, `CCR`, `DCR`, `ISR`, `IRR`).
- **`crates/ioapic`**: Traps `0xFEC0_0000` (`IOREGSEL`/`IOWIN`, 24 pins) and routes PCI GSIs (`10`..`15`) and ISA IRQs (`0`, `4`) to guest vectors; `Pic8259` stubs `0x20-0x21`/`0xA0-0xA1`.
- **TSC-Timed Clocks**: Host TSC frequency is calibrated at boot via PIT channel 2 (`HVOS_TSC_CAL_OK`) and exposed to Linux via `CPUID` leaf `0x4000_0010` (`EAX = TSC_KHZ`, `EBX = 1_000_000`). PIT ch0, `vLAPIC`, and ACPI PM timer (`0x608`) are all TSC-driven.

### 4.3 Guest ACPI Table Synthesis (`crates/linux-boot/src/acpi.rs`)
`linux_loader.rs` places synthesized ACPI tables at GPA `0xE_0000` (`BootParams.acpi_rsdp_addr`):
- `RSDP`, `XSDT`, `FADT` (PM1a blocks `0x600`/`0x604`, PM timer `0x608`), `MADT` (LAPIC + IOAPIC + active-low level overrides for GSI 10–15), and `DSDT` AML (`Scope(\_SB){Device(PCI0){_HID PNP0A03, _PRT}}`).

---

## Chapter 5: Modern VirtIO 1.0 PCI Devices (`blk`, `console`, `vsock`, `gpu`, `input`, `net`)

Every domain sees a virtual PCI Bus 0 (`0x0CF8`/`0x0CFC`) populated with 7 devices:

| BDF | Vendor:Device | Device | Transport | GSI / Vector | Purpose |
|---|---|---|---|---|---|
| `00:00.0` | `8086:1237` | Host Bridge | Config #1 | — | Root bridge |
| `00:01.0` | `1AF4:1003` | `virtio-console` | Legacy I/O `0xC000` | GSI 11 / `0x41` | Guest console TX |
| `00:02.0` | `1AF4:1001` | `virtio-blk` | Legacy I/O `0xC040` | GSI 10 / `0x42` | Writable/persistent `ext4` disk |
| `00:03.0` | `1AF4:1012` | `virtio-vsock` | Legacy I/O `0xC080` | GSI 12 / `0x43` | Guest CID 3 <-> Host echo CID 2:1234 |
| `00:04.0` | `1AF4:1050` | `virtio-gpu` | Modern MMIO BAR4 `0xFE00_0000` | GSI 13 / `0x44` | 2D scanout & `RESOURCE_FLUSH` |
| `00:05.0` | `1AF4:1052` | `virtio-input` | Modern MMIO BAR4 `0xFE00_4004` | GSI 14 / `0x45` | `KEY 1..=127`, `EV_ABS`, `BTN_LEFT/RIGHT` |
| `00:06.0` | `1AF4:1041` | `virtio-net` | Modern MMIO BAR4 `0xFE00_8004` | GSI 15 / `0x46` | MAC `52:54:00:12:34:<id>` |

- Modern VirtIO devices (`crates/virtio-modern`) use 16 KiB 64-bit BAR4 MMIO windows outside guest RAM (`common @0x0000`, `ISR @0x1000`, `device @0x2000`, `notify @0x3000`) decoded via `virtio_modern::mmio::decode` on `#NPF`.
- `GuestRam` walks multi-extent guest RAM via `gmem::Extents` so virtqueues (`SplitVirtqueue`) never assume a single contiguous physical extent.

---

## Chapter 6: Booting Upstream Linux & Deterministic Alpine Linux Containers

### 6.1 `DomLoadLinux = 30` & Guest Memory Layout
`crates/linux-boot` constructs `BootParams` (`0x7000`), a flat GDT (`0x1000`), 2 MiB identity page tables (`0x2000`, covering up to 1 GiB), command line (`0x8000`), ACPI (`0xE_0000`), kernel (`0x10_0000` or `pref_address`), and initrd (`0x80_0000`). Guest RAM scales from 64 MiB up to 256 MiB (`MAX_MEM_PAGES = 65536`).

### 6.2 Deterministic 128 MiB Alpine Linux Rootfs
`cargo xtask build-alpine-guest` unpacks the pinned `alpine-minirootfs-3.21.10-x86_64.tar.gz` (SHA-256 verified), injects `/sbin/init`, `/bin/hvos-fbterm`, `/etc/resolv.conf` (`10.0.2.3`), `/etc/apk/repositories` (`10.0.2.100` + `dl-cdn.alpinelinux.org/alpine/v3.21/{main,community}`), and `/etc/ssl/certs/ca-certificates.crt`, and builds a byte-identical 128 MiB `ext4` image (`alpine-rootfs.img`) using `mke2fs` + `debugfs -w -f` with fixed UUID, hash seed, and `E2FSPROGS_FAKE_TIME`. Only the zero-trimmed prefix (`alpine-rootfs.head`, ~9.4 MiB) is embedded in `dom0-rt`.

### 6.3 Host Wall-Clock Epoch Sync
QEMU launches with `-rtc base=utc`. `sched.rs` forwards 1-byte `0x70`/`0x71` CMOS RTC I/O to the host for `dom0` (`d.id == 1`), `Dom0Backend::read_cmos_epoch()` converts it to UTC Unix seconds, and `spawn_linux_guest_sized()` appends `hvos_epoch=<unix_seconds>` to every Linux guest cmdline so `/sbin/init` runs `date -u -s "@$hvos_epoch"` before networking and TLS verification start.

---

## Chapter 7: Virtual L2 Switching (`NetSwitch`), L2 MAC-NAT, and Outbound HTTPS/TLS

```
+---------+   virtio-net    +-----------+   PORT_UPLINK   +--------------+   SLIRP    +-----+
|  domA   | <=============> | NetSwitch | <=============> | host_net.rs  | <========> | WAN |
| .15:eth0|  Hc::DomNetIo   |  MAC-NAT  |  Hc::HostNetIo  | (1af4:1000)  |  10.0.2.2  | TLS |
+---------+                 | GW_MAC    |                 +--------------+   10.0.2.3 +-----+
|  domB   | <=============> | .35:02    |                                       |
| .16:eth0|                 +-----------+                                       v
+---------+                                                        guestfwd 10.0.2.100:80
                                                                   (xtask HttpResponder)
```

- **`NetSwitch` (`crates/virtio-modern/src/net_gw.rs`)**: 4-port learning L2 switch + per-port `NetGateway` (`10.0.2.2`, `GW_MAC = 52:54:00:12:35:02`, DHCP leases `10.0.2.15`, `10.0.2.16`).
- **Uplink L2 MAC-NAT**: Proxy-ARPs off-switch IPs with `GW_MAC`, rewrites Ethernet MACs while preserving IPv4/TCP headers and checksums, and tracks `guest_ip -> (port, mac)` in an 8-entry NAT table.
- **Local `apk` Repository & Persistent HTTP/1.1**: `xtask/src/qemu.rs` `HttpResponder` serves RSA-SHA256 signed `APKINDEX.tar.gz` (`.SIGN.RSA256.hvos-test@local.rsa.pub`, `abuild-tar --cut`) and PAX-checksummed `hvos-hello-1.0.0-r0.apk`, keeping HTTP/1.1 connections open over QEMU SLIRP's single persistent `guestfwd` chardev.
- **Outbound TLS 1.3**: Alpine `wget` invokes `/usr/bin/ssl_client` (`libssl.so.3`) against `/etc/ssl/certs/ca-certificates.crt` using the synced UTC clock.

---

## Chapter 8: Dirty-Sector `ext4` Block Persistence Across Domain Reboots

- `crates/virtio-modern/src/blk.rs` tracks writes (`VIRTIO_BLK_T_OUT`) in an inline `DirtyBitmap` (`DIRTY_WORDS = 4096` = `262,144` sectors = **128 MiB**, `DISK_DIRTY_BITMAP_BYTES = 32768`).
- `Hc::DomSetDisk = 39` provides `DISK_PERSIST` (4), `DISK_ATTACH` (5), and `DISK_RELEASE` (6) across `DISK_SLOTS = 4` kernel-side slots, wrapped in `dom0`'s RAII `PersistDisk`.
- Rebooting a domain onto a persisted slot passes a 1-sector dummy slice (`disk_cap_mib = 0`) before `DISK_ATTACH` so no throwaway 128 MiB disk is allocated—allowing two 64 MiB Alpine panes + two 128 MiB persistent disks (`384 MiB` total) to run concurrently inside `-m 512M` (`~438 MiB` free).
- `Hc::HostBlkIo = 38` (`crates/kernel/src/host_blk.rs`) allows `dom0` to flush dirty sectors to QEMU's `persist0` disk (`host-blk-sync-test`).

---

## Chapter 9: The 2D Framebuffer Compositor, HiDPI `hvos-fbterm`, and Focus-Routed Input

- **1:1 Native-Aspect Scanouts**: `Hc::DomGpuMode = 40` sets per-domain `virtio-gpu` display dimensions (`600x700` on `1280x800`, `928x1012` on `1920x1080`) queried via `FOCUS_FB_INFO = 7`. `Gpu2d` blits guest scanouts into disjoint viewports (`Hc::DomSetViewport = 33`) with focus-highlighted 4 px trust borders and a top status bar (`FOCUS_DRAW_BAR = 4`).
- **Non-Destructive Cursor**: `FOCUS_DRAW_CURSOR = 6` overlays a `12x19` sprite (`CursorOverlay`), lifted and recomposited automatically around every `with_host_fb` blit.
- **PS/2 HID Bridge & Hotkeys**: `FOCUS_POLL_HID = 3` and `Hc::DomSendInput = 35` forward full US-QWERTY `KEY 1..=127` + `EV_ABS` + `BTN_LEFT/RIGHT` to the focused domain only. `F1`/`F2`/`Alt+Tab`/click switch focus; `Ctrl+Alt+Q` exits the desktop loop cleanly.
- **HiDPI `hvos-fbterm`**: Freestanding static C terminal (`gcc -nostdlib`) using `/dev/dri/card0` dumb buffers, `/dev/ptmx`, and `/dev/input/event*`, supporting `8x16` (`1x`) and `16x32` (`2x`, `Ctrl+=`/`Ctrl+-`) Lat15-VGA16 glyphs.
- **`cargo xtask live-gui`**: Launches QEMU (`-display gtk,gl=off` or `-vnc :0`), `HttpResponder`, and `livegui-persist.img`, auto-injecting `vm-alpine-desktop --persist --font-scale 2`.

---

## Chapter 10: Verification-Driven Systems Engineering with Automated KVM Gates

Every hvOS batch is verified by deterministic, zero-leak regression gates:
- **Host Unit Crates (`scripts/host-crates.txt`)**: `mm`, `svm-defs`, `npt`, `gmem`, `hv-abi`, `hvsh`, `elf64`, `linux-boot`, `vlapic`, `ioapic`, `virtio-modern`, `xtask` (including `every_dom0_command_is_documented_in_usage_md`).
- **KVM QEMU Gates (`scripts/gate-*.sh`)**: `cargo xtask test-qemu --kvm` captures `ttyS0` output, asserts expected markers (`--expect`) and absence of panics/exceptions (`--not`), and checks `mem: free=` before and after every command to guarantee zero leaked 4 KiB frames.
- **Fast Parallel Regressions**: `scripts/gate-25.4.sh` (`p240`–`p243`, `p250`–`p253`), `scripts/gate-26.4.sh` (`p250`–`p253`, `p260`–`p263`), and `scripts/gate-27.4.sh` (`p260`–`p263`, `p270`–`p273`) run 8 KVM gates concurrently (`xargs -P 3`) against a single ISO in under a minute.
- **Baseline Integrity Guard (`scripts/guard.sh --clean`)**: Enforces that protected test harnesses, linker scripts, and `scripts/` remain unmodified relative to `handoff-baseline` and the working tree is clean with zero stray QEMU processes.

---

## Chapter 11: Bare-Metal SMP Multi-Core Bring-Up (`INIT-SIPI-SIPI`, `HSAVE`, ASIDs & Scheduler)

### 11.1 ACPI MADT Enumeration & `INIT-SIPI-SIPI` Trampoline
- `crates/arch-x86_64/src/acpi.rs` (`parse_madt`) walks MADT Type 0 (`Processor Local APIC`) records (`flags & 1 != 0` or online-capable) to collect up to `MAX_CPUS = 32` enabled Local APIC IDs alongside the BSP.
- `crates/kernel/src/smp.rs` (`smp::init`) allocates per-AP 64 KiB kernel stacks (`AP_STACK_BYTES`), initializes per-AP GDT/TSS/IST (`arch_x86_64::gdt::init_ap(id)`), loads the shared IDT, enables each AP's xAPIC, and sets `IA32_GS_BASE` to `&PER_CPU[id]`.
- A 16->32->64-bit trampoline at physical `0x8000` (with GDTs staged at `0x8E00`/`0x8E40` and a temporary 2 MiB identity map in `PML4[0]` using reserved low pages `0x9000`/`0xA000`) wakes each AP sequentially via `INIT` (10 ms) -> `SIPI` (200 us) -> `SIPI`, setting `EFER.LME | EFER.NXE` before `CR0.PG`. Under `-smp 1`, the trampoline and IPI sequence are skipped completely.

### 11.2 Per-CPU SVM Enablement, `IrqSpinLock`, and ASID Generation Allocator
- Each AP allocates its own 4 KiB `VM_HSAVE_PA` frame at boot, mirrors BSP's `HOST_XCR0` via `cpu::enable_xsave`, and executes `arch_x86_64::svm::enable_with_hsave(hsave_pa)` so any core can run `VMRUN`.
- `IrqSpinLock<T>` (`crates/kernel/src/smp.rs`) saves `RFLAGS`, executes `cli`, acquires `spin::Mutex`, and drops the `ManuallyDrop<MutexGuard>` before restoring `IF`. It protects `memory::FRAMES`, `domain::TABLE`, `host_blk::DISK`, `hypercall::DISK_SLOT_TABLE`, and SMP queues; `arch_x86_64::serial` uses an atomic spinlock to prevent interleaved SMP logs.
- `PerCpu` holds per-CPU `next_asid`, `asid_gen`, `timer_depth`, `fast_host_tick`, and `preempted` (`gs:[0]`). `smp::prepare_asid(d)` assigns a core-local ASID + `TLB_CTL` (flushing on CPU migration or generation wrap) and records `d.last_apic_id`.

### 11.3 Concurrent AP Dispatch (`Hc::DomSmpRun`)
- `Hc::DomSmpRun = 42` supports `SMP_RUN_SUBMIT = 0` (run to completion), `SMP_RUN_POLL = 1` (returns `Busy` while in flight or `Ok(last_apic_id)` once done), and `SMP_RUN_SUBMIT_SLICE = 2` (runs one `UNPAUSE_PREEMPT_BUDGET` slice on an AP).
- `ap_scheduler_loop` uses a race-free `cli` -> check `SMP_READY_QUEUE` -> `sti; hlt; cli` loop woken by fixed IPI (`lapic::WAKEUP_VECTOR = 0x21`). `smp-probe` (`Hc::SmpInfo = 41`) and `vm-smp-test` verify `-smp 4` bring-up and concurrent multi-core `VMRUN`.

---

## Chapter 12: Bare-Metal PCIe NVMe Storage & Physical Slot Persistence

### 12.1 PCIe NVMe 1.4/2.0 Controller Driver (`crates/kernel/src/nvme.rs`)
- Scans PCI buses `0..8` (`0x0CF8`/`0x0CFC`) for `class=0x01`, `subclass=0x08`, `prog_if=0x02`, enables Bus Master + Memory Space, and maps BAR0 MMIO uncached (`P | RW | PWT | PCD | PS | NX` 2 MiB PDEs via HHDM).
- Resets the controller (`CC.EN = 0` -> `CSTS.RDY == 0`), allocates 5 permanent boot-time 4 KiB DMA pages (`ASQ`, `ACQ`, `IOSQ`, `IOCQ`, bounce buffer), issues `Identify Controller` (`CNS = 1`) and `Identify Namespace 1` (`NSID = 1`, parsing `NSZE` and `FLBAS`/`LBAF` for 512B or 4096B LBAs), creates polled I/O CQ/SQ (`qid = 1`), and serves synchronous `read`/`write`/`flush` via CQE phase-bit polling.
- `crates/kernel/src/host_blk.rs` probes `nvme` first and falls back cleanly to legacy `virtio-blk-pci` (`1af4:1001`) when no NVMe controller is present.

### 12.2 Per-Slot NVMe Persistence & Multi-Core HiDPI Alpine Desktop
- `dom0` partitions host NVMe LBA space by `NVME_SLOT_STRIDE_SECTORS = 262_144` (128 MiB per slot: slot 0 at LBA `0`, slot 1 at LBA `262144`).
- `vm-alpine-desktop --smp-test` (`gate-26.3.sh` under `-smp 4` + 280 MiB NVMe) runs `domA` (`10.0.2.15`, slot 0) and `domB` (`10.0.2.16`, slot 1) concurrently across AP cores in `600x700` HiDPI panes, flushes dirty `ext4` sectors to NVMe via `Hc::HostBlkIo`, releases both RAM slots completely, respawns fresh `domA2`/`domB2` restoring dirty sectors strictly from NVMe via `DISK_WRITE_SECTOR = 8`, and verifies both persisted markers survive (`HVOS_ALPINE_SMP_OK`).

---

## Chapter 13: Qubes-Style Zero-Trust Compartmentalization (`DomCaps`, `sec-audit`, `dom0`-Mediated Clipboard, and Default-Deny `qrexec` `vm-copy`)

### 13.1 Per-Domain Capability Masks (`DomCaps`) & Security Audit Ring (`sec-audit`)
- `crates/hv-abi/src/lib.rs` defines `DomCaps` bitflags stored on every `Domain` (`caps: u64`, defaulting to `CAP_ALL = 0x3F`): `CAP_NET_WAN` (`1<<0`), `CAP_NET_PEER` (`1<<1`), `CAP_CLIPBOARD_OUT` (`1<<2`), `CAP_CLIPBOARD_IN` (`1<<3`), `CAP_FILE_XFER` (`1<<4`), and `CAP_GRANT_OFFER` (`1<<5`).
- `Hc::DomSetCaps = 43` (`dom0`-only) provides `CAPS_SET = 0`, `CAPS_GET = 1`, `CAPS_AUDIT_READ = 2`, and `CAPS_AUDIT_CLEAR = 3`.
- Unauthorized hypercalls (`Hc::GrantOffer` without `CAP_GRANT_OFFER`, unprivileged `domU` calling `dom0`-only hypercalls, or denied clipboard/file transfers) return `-EPERM` and append a 32-byte `SecAuditEntry` (`seq`, `tsc`, `dom_id`, `op_code`, `missing_cap`) to the `IrqSpinLock`-protected 64-entry `SEC_AUDIT` ring buffer (`sec-audit`, `sec-cap-test`).
- `NetSwitch` (`crates/virtio-modern/src/net_gw.rs`) enforces `PORT_CAP_NET_WAN` and `PORT_CAP_NET_PEER` per switch port (synced by `NetFabric::bind`), dropping unauthorized WAN or peer Ethernet frames.

### 13.2 `dom0`-Mediated Secure Clipboard (`Ctrl+Shift+C` / `Ctrl+Shift+V`)
- Guests have zero direct clipboard visibility across domains: `/bin/hvos-clip` communicates only with that domain's isolated `VirtioVsock` port `1235` `clip_out` / `clip_in` buffers (`crates/kernel/src/virtio.rs`).
- `Hc::DomClipboard = 44` (`CLIP_PULL = 0`, `CLIP_PUSH = 1`, `CLIP_BAR_SET = 2`, `CLIPBOARD_MAX = 4096`) enforces `CAP_CLIPBOARD_OUT` on copy and `CAP_CLIPBOARD_IN` on paste, logging denials to `SEC_AUDIT`.
- `GlobalClipboard` in `dom0` implements Qubes one-shot semantics: `Ctrl+Shift+C` pulls the focused domain's staged selection and displays `[CLIP: dom<id> <len>B]` in `FOCUS_DRAW_BAR`; `Ctrl+Shift+V` pushes into the newly focused domain and clears both `GlobalClipboard` and the status-bar badge (`vm-clipboard-test`).

### 13.3 Default-Deny `qrexec` Policy & `vm-copy` (`hvos.Filecopy`)
- `RpcPolicyTable` in `dom0` stores `(src_dom, dst_dom, service) -> allow|deny` rules, defaulting to `Deny` when no matching rule exists (`policy-list`, `policy-set`).
- `Hc::DomFileXfer = 45` (`XFER_PULL = 0`, `XFER_PUSH = 1`, `XFER_AUDIT_POLICY = 2`, `FILE_XFER_MAX = 32768`) bridges `/bin/hvos-filexfer` over `VirtioVsock` port `1236` (`xfer_out`/`xfer_in`), enforcing `CAP_FILE_XFER` on both domains (`vm-copy`, `vm-qrexec-test`).

### 13.4 Zero-Trust Workstation (`vm-alpine-desktop --qubes-test`)
- `domA` (`work`, blue border, `CAP_ALL & !CAP_NET_PEER`) and `domB` (`vault`, emerald border, air-gapped `CAP_CLIPBOARD_IN | CAP_FILE_XFER`) run concurrently on `-smp 4` in `600x700` HiDPI panes with `[WORK]` / `[VAULT]` status-bar badges and atomic SMP `Uart16550` line buffering (`gate-27.3.sh`).
- `vault` network egress and unauthorized clipboard exfiltration are blocked and audited, while `dom0`-mediated clipboard paste and policy-gated `vm-copy` deliver data into `/home/user/QubesIncoming/dom<src>/` and flush dirty `ext4` sectors to bare-metal NVMe with zero leaked frames (`HVOS_ALPINE_QUBES_OK`).

---

## Chapter 14: Browser-Style Tabbed MicroVMs & Ephemeral Disposable Domains (`@dispvm`)

### 14.1 Multi-Tab Session Manager & Top Tab-Bar Compositor (`TabManager`, `FOCUS_DRAW_TABS`)
- `TabManager` (`crates/dom0-rt/src/tabs.rs`) tracks up to `MAX_TABS = 4` active domains `(tab_idx, dom_id, label, trust_zone, slot_opt, net_port, is_disposable)` and toggles between `ViewMode::Tabbed` (active tab maximized at `1264x752` on `1280x800` while background tabs remain running with `visible = false`) and `ViewMode::Split` (active tabs tiled side-by-side with non-overlapping 4 px trust borders).
- `Hc::DomSetFocus` op `FOCUS_DRAW_TABS = 8` (`TabBarReq`, `crates/hv-abi/src/lib.rs`) renders numbered trust-zone tab pills (`[1: WORK] [2: VAULT] [3: DISP*] ... [TAB|SPLIT] [CLIP: ...]`) in `gpu2d::render_status_bar_tabs`.
- `virtio-modern::input::Hotkeys` intercepts `Ctrl+1..4` (`KeyAction::TabSelect`) and `Ctrl+Tab` (`KeyAction::ToggleViewMode`) in `dom0`'s `HidBridge` (`vm-tabs-test`, `HVOS_TABS_OK`).

### 14.2 Dynamic AppVM Tab Lifecycle (`Ctrl+T` / `Ctrl+W`)
- `TabSession` (`crates/dom0-rt/src/shell.rs`) couples `TabManager`, `NetFabric`, and optional NVMe-backed `PersistDisk` slots: `tab_open` (`Ctrl+T` / `tab-open`) allocates the lowest free `NetSwitch` port (`10.0.2.15..18`), applies `TrustZone::default_caps()`, boots a fresh domain, and focuses it immediately.
- `tab_close` (`Ctrl+W` / `tab-close`) flushes dirty sectors to NVMe if persistent, detaches the `NetSwitch` port (`NetFabric::unbind`), destroys the domain, compacts remaining tabs (`compact_remove`), and redraws the tab bar (`vm-tab-lifecycle-test`, `HVOS_TAB_LIFECYCLE_OK`).

### 14.3 Pre-Warmed Instant Disposable Tabs (`DispVmPool` / `Ctrl+Shift+T`)
- `DispVmPool` maintains a 1-slot standby `TrustZone::Disposable` (`[DISP]` amber border, `CAP_NET_WAN | CAP_CLIPBOARD_IN | CAP_FILE_XFER` with `CAP_NET_PEER` revoked) domain booted in pure RAM with `visible = false` and zero `PersistDisk` / NVMe writeback.
- `Ctrl+Shift+T` (`KeyAction::DispTabNew`) or `dispvm-open` promotes the pre-warmed domain instantaneously into `[N: DISP]` and replenishes the pool when memory allows; closing it with `Ctrl+W` destroys every frame with zero NVMe persistence (`vm-dispvm-test`, `HVOS_DISPVM_OK`).

### 14.4 `hvos.OpenInDispVM` & Tabbed Workstation (`vm-alpine-desktop --tabs`)
- `RpcPolicyTable` supports the `DOM_DISPVM` (`dispvm`) sentinel destination for service `"hvos.OpenInDispVM"` (`vm-open-dispvm <src_dom> <src_path>`), enforcing default-deny policy + `CAP_FILE_XFER` before pulling via `VirtioVsock` port `1236`, opening a fresh `[DISP]` tab, and streaming the file into `/home/user/QubesIncoming/dom<src>/<filename>`.
- `cargo xtask live-gui` launches `vm-alpine-desktop --tabs --font-scale 2` on `-smp 4` + NVMe (`[1: WORK]` + `[2: VAULT]`), and `vm-alpine-desktop --tabs-test` verifies the full end-to-end workflow under KVM (`HVOS_ALPINE_TABS_OK`).

---

## Chapter 15: Compartmentalized Driver Domains (`sys-net`) & Bare-Metal PCIe Ethernet (`e1000e`)

### 15.1 Isolating Physical Network I/O (`CAP_NET_DRV` & `hvchan` Packet Rings)
In Qubes-style architectures, parsing untrusted Ethernet frames directly inside `dom0` expands the trusted computing base. Batch 29 moves host NIC ownership into an unprivileged **`sys-net`** driver domain (`crates/dom0-rt/src/sys_net.rs`, `NetVmSession`):
- `crates/hv-abi` defines **`CAP_NET_DRV = 1 << 6`** (excluded from default `CAP_ALL = 0x3F`).
- `Hc::HostNetIo` (`37`) in `crates/kernel/src/hypercall.rs` authorizes any domain holding `CAP_NET_DRV` (while keeping `dom0` permitted for legacy diagnostic probes); any unprivileged domain without `CAP_NET_DRV` receives `-EPERM` and emits a `SEC_AUDIT` denial entry (`cap=0x40`).
- `sys-net` offers a 4 KiB grant page (`Hc::GrantOffer` at GPA `0x80000`) formatted as a dual-ring **`hvchan::Channel`** (Ring A: `sys-net -> dom0` RX frames + initial 6-byte NIC MAC; Ring B: `dom0 -> sys-net` TX frames). `dom0` maps this page at `FOREIGN_GPA` (`0x0200_0000`) and exchanges frames exclusively through lock-free SPSC rings without touching `HostNetIo`.

### 15.2 Bare-Metal PCIe Intel `e1000e` (`8086:10D3` / `8086:100E`) Driver
To run on physical AMD Ryzen workstations beyond QEMU's `virtio-net-pci`, `crates/kernel/src/e1000e.rs` implements a bare-metal polled Ethernet driver for Intel 82574L (`8086:10D3`) and 82540EM (`8086:100E`):
- Scans PCI buses `0..8` (`0x0CF8`/`0x0CFC`), enables Memory Space + Bus Master in PCI Command, and maps the 128 KiB BAR0 MMIO register window uncached (`P | RW | PWT | PCD | PS | NX`) through the HHDM.
- Resets the controller (`CTRL.RST`), masks interrupts (`IMC = 0xFFFF_FFFF`), reads the hardware MAC from `RAL0`/`RAH0`, and raises link (`CTRL.SLU | CTRL.ASDE`).
- Allocates permanent boot-time 32-entry RX and TX DMA descriptor rings (`16 B` descriptors) with `2048 B` packet buffers (`RCTL.EN`, `TCTL.EN`).
- `crates/kernel/src/host_net.rs` probes `e1000e` first and automatically falls back to `virtio-net-pci` when absent (`host-e1000e-probe` verifies TX/RX ARP round-trip -> `HVOS_HOST_E1000E_OK`).

### 15.3 Built-In RFC 2131 DHCPv4 Client, ARP Discovery & L3 SNAT/DNAT
Real LANs do not use QEMU SLIRP's hard-coded `10.0.2.0/24` subnet. Batch 29 adds:
- **`DhcpClient`** (`crates/dom0-rt/src/dhcp_client.rs`): executes `DHCPDISCOVER -> DHCPOFFER -> DHCPREQUEST -> DHCPACK` over `sys-net`'s `hvchan` rings, parses Options `1` (subnet mask), `3` (router), `6` (DNS), `51` (lease time), and `54` (server ID), and resolves the upstream router's Ethernet MAC dynamically via ARP.
- **L3 SNAT/DNAT in `NetSwitch`** (`crates/virtio-modern/src/net_gw.rs`): `configure_uplink_l3(uplink_ip, dns_ip)` rewrites outbound guest IPv4 source addresses (`10.0.2.15..18`) to `sys-net`'s leased LAN IP (recomputing IPv4 and TCP/UDP checksums), translates inbound replies back to the owning guest port, and propagates upstream DNS Option 6 into every guest's DHCP lease (`sys-net-dhcp-test` on `192.168.76.0/24` -> `HVOS_SYSNET_DHCP_OK`).

### 15.4 Crash-Isolated `sys-net` Hot-Restart & Bare-Metal Ryzen Hardening
- **`NetVmSession::restart` & `sys-net-restart`**: cleanly unmaps `FOREIGN_GPA`, destroys the active `sys-net` domain, reclaims all frames, spawns a fresh `sys-net` (`CAP_NET_DRV`), re-runs `DhcpClient` + ARP discovery, and reattaches all active `TabSession` network ports (`NetFabric::attach_sysnet`) without interrupting running `WORK` or air-gapped `VAULT` tabs (`vm-alpine-desktop --sysnet-test` -> `HVOS_SYSNET_RECOVERY_OK`, zero leaked frames).
- **Physical AMD Ryzen Boot Hardening**: `crates/arch-x86_64/src/serial.rs` detects absent legacy COM1 UARTs (`0x3FD` floating `0xFF`) and bounds TX LSR polling so modern Ryzen (`Zen 2`–`Zen 5`) motherboards never hang at early boot, falling back to an immediate Limine framebuffer status bar in `crates/kernel/src/main.rs`. Complete bare-metal BIOS/UEFI and USB flashing (`dd` / `Rufus`) instructions live in `docs/HARDWARE.md`.

---

## Chapter 16: Graphical Linux Desktops (`Xorg`/`Openbox`) & Framebuffer Gaming (`fbDOOM`) in MicroVMs

### 16.1 High-Memory GUI Tab Profile (`TrustZone::GuiWork`, `256 MiB` RAM)
Full X11 desktop stacks (`Xorg` + `Openbox` + `PCManFM` + `Dillo`) require more RAM than lightweight `64 MiB` terminal containers. Batch 30 introduces per-tab memory profiles in `crates/dom0-rt/src/tabs.rs`:
- **`TrustZone::GuiWork` (`[GUI]`)**: cyan/teal border (`0x0006_B6D4`), `guest_ram_mib = 256` (`65536` frames via `DomCreate`), capability mask `CAP_NET_WAN | CAP_CLIPBOARD_IN | CAP_CLIPBOARD_OUT | CAP_FILE_XFER` (`CAP_NET_PEER` revoked).
- **`tab-open gui [--persist]`**: spawns a `256 MiB` `[GUI]` tab at native `1264x752` resolution; `cargo xtask live-gui` defaults to `-m 1536M` so `[GUI]` (`256 MiB`), `[VAULT]` (`64 MiB`), `[DISP]` (`64 MiB`), and NVMe slots run concurrently with generous headroom.
- **Zero-Drift Pointer Scaling**: `screen_to_viewport_abs` in `crates/virtio-modern/src/input.rs` uses nearest-integer rounding across `1264x752` (`Tabbed`) and `600x752` (`Split`) viewports below the top tab bar (`vm-gui-profile-test` -> `HVOS_GUI_PROFILE_OK`).

### 16.2 Reproducible `alpine-gui` Rootfs (`Xorg fbdev` + `Openbox` + `PCManFM` + `Dillo`)
`xtask/src/alpine_gui.rs` (`cargo xtask build-alpine-gui [--arch x86_64] [--force]`) builds and caches `target/alpine-gui/gui-rootfs.ext4`:
- Packages Alpine minirootfs with `xorg-server`, `xf86-video-fbdev`, `openbox`, `pcmanfm`, `xterm`, `dillo`, `ttf-dejavu`, `eudev`, and `xprop`.
- Installs `/etc/xorg-hvos.conf` (`Driver "fbdev"`, `/dev/fb0`, `1264x752x32`) and `/etc/init.d/hvos-openbox` for `hvos_gui=openbox`.
- `xtask/src/iso.rs` auto-stages `gui-rootfs.ext4` (or `--gui-rootfs <path>`) when present, while `TERM_INIT` provides a fast deterministic offline `fbdev` fallback so KVM gates verify `HVOS_XORG_OPENBOX_OK` and `Gpu2d` pixel blits (`vm-alpine-xorg-test` -> `HVOS_XORG_TAB_OK`) without requiring external network access.

### 16.3 Framebuffer `fbDOOM` + Freedoom (`doom-tab` / `Ctrl+Shift+D`)
- `xtask/src/alpine_gui.rs` bundles `/usr/bin/fbdoom`, `/usr/share/doom/freedoom1.wad`, and `/etc/init.d/hvos-doom`.
- For offline/deterministic runs, `xtask/src/iso.rs` compiles a freestanding DRM/evdev Doom-engine harness (`/bin/hvos-doom`) that renders a 3D perspective corridor + HUD (`1264x752x32`, `950,528` pixels -> `HVOS_FBDOOM_OK`), responds to `Enter`/`Space` on `/dev/input/event0` with a muzzle-flash frame update (`1,901,056` pixels -> `HVOS_FBDOOM_INPUT_OK`), and exits cleanly.
- `KeyAction::DoomTabNew` (`Ctrl+Shift+D`) and `doom-tab` launch an ephemeral pure-RAM `[DISP]` tab running `hvos_gui=doom` (`vm-doom-test` -> `HVOS_DOOM_TAB_OK`, zero NVMe writeback on `Ctrl+W`).

### 16.4 Full Multi-Tab GUI Workstation (`vm-alpine-desktop --gui` & `--gui-test`)
- `vm-alpine-desktop --gui` boots `Tab 1 [GUI]` (`256 MiB`, Openbox X11, NVMe slot 0) and `Tab 2 [VAULT]` (`64 MiB`, air-gapped, NVMe slot 1) in `ViewMode::Tabbed` at `1264x752`, with `Ctrl+Shift+D` ready for `fbDOOM` and `Ctrl+Shift+Q` returning cleanly to `dom0>`.
- `vm-alpine-desktop --gui-test` verifies all three tabs (`[GUI]`, `[VAULT]`, `[DISP]`/`fbDOOM`) concurrently on `-smp 4 -m 1536M` + NVMe: `Ctrl+1..3` + `Ctrl+Tab` switching, `Ctrl+Shift+C/V` clipboard paste into `[GUI]`, `[VAULT]` air-gap enforcement, `Ctrl+W` zero-NVMe disposable teardown, NVMe dirty-sector flushes on `GUI` and `VAULT`, and zero leaked frames (`HVOS_ALPINE_GUI_WORKSTATION_OK`).

---

## Chapter 17: Multi-vCPU Guest SMP (`INIT-SIPI-SIPI`, Dynamic ACPI MADT & Parallel Host Scheduling)

### 17.1 Per-Domain vCPU Table (`MAX_VCPUS_PER_DOM = 4` & `Hc::DomSetVcpus = 46`)
Earlier batches gave every guest domain a single `SvmVcpu` (`vcpu 0`). Batch 31 extends `crates/kernel/src/domain.rs` and `crates/hv-abi/src/lib.rs` to support up to `4` vCPUs per domain:
- **`ApVcpu` & `VcpuState`**: `vcpu 0` (BSP) starts in `VcpuState::Runnable`, while secondary vCPUs (`vcpu 1..N-1`) are allocated as `ApVcpu` structs in `Domain::ap_vcpus`, each owning a dedicated 4 KiB `VMCB` frame (plus host-save/IOPM/MSRPM frames tracked in `Domain::allocs` and freed by `Domain::destroy`), `Vlapic`, `GuestMsrs` (`IA32_APIC_BASE = 0xFEE0_0800` with BSP bit cleared), and XSAVE/FXSAVE area, initialized in `VcpuState::WaitSipi`.
- **`Hc::DomSetVcpus = 46`**: `VCPU_OP_SET_COUNT` (`0`) configures `1..=4` vCPUs on a non-running domain; `VCPU_OP_QUERY` (`1`) returns `VcpuInfo` (32 B: `vcpu_id`, `apic_id`, `state`, `nr_vcpus`, `vmcb_pa`, `rip`); `VCPU_OP_READ_MADT` (`2`) reads back the guest's ACPI MADT (`0xE0200`) for verification (`vm-madt-smp-test` -> `HVOS_GUEST_MADT_SMP_OK`).

### 17.2 Dynamic Guest ACPI MADT & Per-vCPU `CPUID`
- `linux_boot::acpi::build_tables_for_vcpus` (`crates/linux-boot/src/acpi.rs`) emits `N` enabled `Processor Local APIC` entries (`type = 0`, `len = 8`, `acpi_id = 0..N-1`, `apic_id = 0..N-1`, `flags = 1`) in the guest ACPI MADT (`APIC`) with recomputed checksum.
- `crates/kernel/src/cpuid.rs` populates Leaf `0x1` (`EBX[31:24]` = `vcpu_id`, `EBX[23:16]` = `nr_vcpus`, `EDX[28]` = `HTT`), masks x2APIC (`ECX[21]`) and `TopoExt`, zeroes Leaf `0x0B`, and sets AMD Leaf `0x8000_0008` `ECX[7:0] = nr_vcpus - 1` so Linux discovers `N` symmetric CPUs from ACPI MADT + CPUID.

### 17.3 Virtual LAPIC `ICR` Emulation (`INIT-SIPI-SIPI` & Fixed IPIs)
`crates/vlapic/src/lib.rs` and `crates/kernel/src/domain.rs` (`deliver_ipi` / `deliver_ipi_from`) emulate guest-to-guest AP bring-up and inter-processor interrupts across both xAPIC MMIO (`0xFEE0_0300`/`0xFEE0_0310`) and x2APIC MSR `0x830`:
- **`DELIVERY_INIT` (`0b101`)**: resets target AP's VMCB to real-mode `WAIT_SIPI` state.
- **`DELIVERY_STARTUP` (`0b110`, vector `VV`)**: sets target AP's `CS.selector = VV << 8`, `CS.base = (VV as u64) << 12`, `RIP = 0`, `RFLAGS = 0x2`, `CR0 = 0x6000_0010` (`EFER = 0x1000` keeping `SVME` set), and transitions `WAIT_SIPI -> RUNNABLE`.
- **`DELIVERY_FIXED` (`0b000`)**: supports physical and flat-logical (`LDR`/`DFR`) destinations as well as self/all-excluding-self shorthands, latching `vector` into target `vlapic.irr` (`pop_irr` -> `VMCB.EVENTINJ` on `VMRUN` when `RFLAGS.IF == 1`) and kicking the host core (`vm-guest-ipi-test` -> `HVOS_GUEST_IPI_OK`).

### 17.4 Parallel Physical-AP Scheduling & `2-vCPU` `[GUI]` Tabs
- Under `-smp >= 2`, `sched::run_to_end` dispatches runnable `ApVcpu`s onto spare physical host APs via `SMP_VCPU_QUEUE` (`run_ap_vcpu_parallel` in `crates/kernel/src/sched.rs`), while `DOM_DEV_LOCKS` (`lock_dev`) serializes shared `uart`/`virtio`/`pci`/`ioapic`/`pit`/`pic` accesses and `Ioapic::route_gsi_target` + `Domain::raise_gsi` route device interrupts to the programmed destination vCPU (`CONFIG_SMP=y` Linux boots cleanly with `nproc == 2` in `vm-alpine-smp-test` -> `HVOS_LINUX_SMP_OK nproc=2`).
- `TrustZone::GuiWork` (`[GUI]`) defaults to `guest_vcpus = 2` (`256 MiB` RAM) in `crates/dom0-rt/src/tabs.rs`, and `vm-alpine-desktop --smp-test` under `-smp 4 -m 1536M` verifies concurrent `2-vCPU` `[GUI]` Openbox (`nproc == 2`), `1-vCPU` air-gapped `[VAULT]`, and `1-vCPU` `[DISP]` `fbDOOM` with NVMe persistence and zero leaked frames (`HVOS_GUI_SMP_WORKSTATION_OK`).

---

## Chapter 18: Real Alpine X11 Apps, Playable Freedoom & Per-Tab Workload Profiles

### 18.1 Zero-RAM-Overhead `/dev/vdb` `gui-rootfs.ext4` Overlay (`DISK_ATTACH_GUI_RO = 9`)
Staging 152 Alpine X11/Openbox/Mesa packages (`512 MiB` `target/alpine-gui/gui-rootfs.ext4`) inside `dom0` or guest RAM would exhaust physical memory. Instead, Batch 32 attaches `gui-rootfs.ext4` as a secondary read-only host `virtio-blk-pci` drive (`readonly=on`) and exposes it selectively to `[GUI]` and `[DISP]` domains:
- **Host Probing (`crates/kernel/src/host_blk.rs`)**: `host_blk::init` probes both the writable persistence disk (`DISK` or bare-metal NVMe) and the secondary read-only `VIRTIO_BLK_F_RO` device (`GUI_DISK`, `gui_sectors`, `gui_read`).
- **Guest `00:07.0` (`VirtioBlkRo`)**: `Hc::DomSetDisk` op `DISK_ATTACH_GUI_RO = 9` enables PCI slot `00:07.0` (`BAR0 = 0xC0C1`, `BLK2_GSI = 11`) in `crates/kernel/src/pci.rs` and `VirtioBlkRo` (`crates/kernel/src/virtio.rs`), serving guest sector reads directly from `GUI_DISK` while refusing writes. `sched::reassert_level_irqs` re-asserts pending level-triggered `virtio-blk` IRQs on IOAPIC pin unmask so concurrent SMP completions are never lost.
- **Guest `/init` Overlay (`xtask/src/iso.rs`)**: when `/dev/vdb` is present, `/sbin/init` mounts `mount -t ext4 -o ro /dev/vdb /mnt/gui`, appends `/mnt/gui/usr/bin:/mnt/gui/bin` to `PATH`, exports `LD_LIBRARY_PATH`, and symlinks `/lib/ld-musl-x86_64.so.1`, `/usr/lib`, `/usr/libexec`, `/usr/sbin`, `/etc/{xdg,fonts,X11,xorg-hvos.conf}`, `/root/.config/{openbox,pcmanfm}`, `/usr/share/{doom,X11,fonts,openbox,...}`, and `/etc/init.d/hvos-{openbox,doom}` (`vm-gui-disk-test` -> `HVOS_GUI_ROOTFS_MOUNT_OK`).

### 18.2 Real `Xorg :0` + `Openbox` + `xterm` + `PCManFM` Session
`xtask/src/alpine_gui.rs` packages real Alpine v3.21 X11 binaries (`xorg-server`, `xf86-video-fbdev`, `xf86-input-evdev`, `openbox`, `pcmanfm`, `xterm`, `dillo`, `ttf-dejavu`, `font-misc-misc`, `eudev`, `xprop`, `xsetroot`) with:
- **`/etc/xorg-hvos.conf`**: disables `AutoAddDevices` (no `systemd-logind` needed), binds `evdev` keyboard (`/dev/input/event0`) and pointer (`/dev/input/event1`), and drives `/dev/dri/card0` at `1264x752x32` via `modesetting` (`AccelMethod "none"`, `SWcursor "true"`, keeping `fbdev` as fallback).
- **Autostart & Desktop Wallpaper**: `/root/.config/openbox/autostart` and `/root/.config/pcmanfm/default/desktop-items-0.conf` paint a dark slate `#162436` root background (`xsetroot` + `pcmanfm --desktop`) and launch `xterm -geometry 90x28+40+40` after polling `/tmp/.X11-unix/X0` (`vm-real-xorg-test` -> `HVOS_REAL_XORG_SESSION_OK display=:0 ob=1 xterm=1 pcmanfm=1`, `px=1901002`, zero leaked frames).

### 18.3 Real Playable `fbDOOM` (`freedoom1.wad`) Engine & Input
`xtask/src/alpine_gui.rs` (`ensure_freedoom_wad` + `ensure_fbdoom_bin`) downloads Freedoom Phase 1 (`freedoom1.wad`, `28.8 MiB`) and compiles a static x86_64 `fbdoom` ELF from `maximevince/fbDOOM` (`NOSDL=1`) with:
- **Non-Blocking Linux `evdev` Input (`FBDOOM_EVDEV_INPUT_C`)**: reads `/dev/input/event0` directly for `WASD`/arrows, `Ctrl` (fire), `Space` (use), `Enter` (menu), `Esc` (pause), `Shift` (run), `Tab` (map), and `1-7`/`Y`/`N`.
- **Immediate Scanout Flush**: patches `i_video_fbdev.c` with `ioctl(fd_fb, FBIOPAN_DISPLAY, &fb)` after each frame `write()` so `virtio_gpudrmfb` blits `960x600` (`Auto-scaling factor: 3`) continuously into the `1264x752` viewport (`vm-real-doom-test` -> `HVOS_REAL_DOOM_WAD_OK`, `Ctrl+W` clean close, zero leaked frames).

### 18.4 Per-Tab Workload Profiles (`tab-open <zone> [cli|xorg|doom]`)
`crates/dom0-rt/src/tabs.rs` defines `TabProfile` (`Cli`, `Xorg`, `Doom`) with `TrustZone::default_profile()` (`GuiWork -> Xorg`, `Disposable -> Doom`, `Work | Vault | Dev -> Cli`), and `tab-open [work|vault|dev|gui|disp] [cli|xorg|doom] [--persist]` attaches `/dev/vdb` automatically for `Xorg` and `Doom`. `vm-alpine-desktop --apps-test` verifies `Tab 1 [GUI]` (`2 vCPUs`, `256 MiB`, `Xorg`, NVMe slot 0), `Tab 2 [VAULT]` (`1 vCPU`, `64 MiB`, `Cli`, air-gapped, NVMe slot 1), and `Tab 3 [DISP]` (`1 vCPU`, `64 MiB`, `Doom`, pure RAM) running concurrently under `-smp 4 -m 1536M` with `qrexec` clipboard isolation, `Ctrl+W` disposable teardown, NVMe flushes, and zero leaked frames (`HVOS_REAL_APPS_WORKSTATION_OK`).

---

## Chapter 19: VirtIO-Sound PCM Audio, Focus-Isolated Tab Mixing & Host AC97 Bridge

### 19.1 `virtio-snd` PCI Device (`00:08.0`, `1AF4:1019`) & Transitional VirtIO 1.0 Transport
Upstream Linux 6.12 `sound/virtio/virtio_card.c` (`virtsnd_validate`) requires `VIRTIO_F_VERSION_1` (bit 32) and `virtsnd_find_vqs` probes all four virtqueues (`control = 0`, `event = 1`, `tx = 2`, `rx = 3`):
- **PCI Slot & `SND_ATTACH = 10`**: `Hc::DomSetDisk` op `SND_ATTACH = 10` (`crates/hv-abi/src/lib.rs`, `crates/kernel/src/hypercall.rs`) exposes PCI slot `00:08.0` (`Vendor 0x1AF4`, `Device 0x1019`, `Subsystem 0x0019` = `VIRTIO_ID_SOUND`, Class `0x040100`, `SND_GSI = 12`) as a transitional VirtIO 1.0 device carrying both `BAR0 = 0xC0E1` (32-byte I/O window `0xC0E0..=0xC0FF`) and `BAR4 = 0xFE00_C004` (`16 KiB` MMIO `CommonCfg<4>` advertising `VIRTIO_F_VERSION_1`).
- **Device Configuration & `control` Queue (`0`)**: `VirtioSnd` (`crates/kernel/src/virtio_snd.rs`) advertises `jacks = 1`, `streams = 1`, `chmaps = 1`, `controls = 0`, and answers `VIRTIO_SND_R_JACK_INFO`, `VIRTIO_SND_R_PCM_INFO` (playback stream 0 supporting `44.1 kHz` / `48 kHz`, `S16_LE`, 1–2 channels, without `VIRTIO_SND_PCM_F_EVT_PERIOD_ELAPSED` so ALSA advances `hw_ptr` directly on `tx` completions), and `VIRTIO_SND_R_CHMAP_INFO` (stereo `FL`/`FR`) (`vm-snd-probe-test` -> `HVOS_VIRTIO_SND_PROBE_OK`, `/dev/snd/pcmC0D0p`).

### 19.2 PCM Stream State Machine, `15 ms` Period Pacing & `64 KiB` TX Ring Buffer
- **State Machine & XRUN Recovery**: `VirtioSnd::build_control_resp` implements `SET_PARAMS` -> `PREPARE` -> `START` -> `STOP` -> `RELEASE`. Crucially, `handle_pcm_ctrl` permits `Idle -> Prepared` once stream parameters are negotiated (`rate_hz != 0`) so ALSA's `PCM_STOP -> PCM_RELEASE -> PCM_PREPARE` XRUN recovery succeeds without re-sending `SET_PARAMS`.
- **TX Ring Drain & `15 ms` TSC Pacing**: `queue 2` (`tx`) strips the 4-byte `virtio_snd_pcm_xfer` header, copies raw `S16_LE` PCM samples into a heap-allocated `64 KiB` per-domain circular ring buffer (`SND_RING_CAP = 65536`), writes back `virtio_snd_pcm_status { status: VIRTIO_SND_S_OK, latency_bytes }`, and raises `SND_GSI` (`12`). Because `aplay` pre-fills all 4 periods (`start_threshold == buffer_size`), draining all chains immediately would wrap `hw_ptr` back to `0` before Linux's `elapsed_period` workqueue runs; `VirtioSnd::tick` / `service_tx` therefore complete at most 1 period per kick/tick with `15 ms` TSC pacing (`last_tx_tsc`) wired into both BSP (`run_until_switch`) and AP (`run_ap_vcpu_parallel`) scheduler loops in `crates/kernel/src/sched.rs`.
- **`SND_STATS = 11` & `SND_DRAIN = 12`**: allow `dom0` to inspect `SndStats` (40 B: `total_tx_bytes`, `total_tx_frames`, `nonzero_samples`, `buffered_bytes`, `state`, `rate_hz`, `channels`) and drain buffered PCM bytes (`vm-snd-pcm-test` -> `HVOS_VIRTIO_SND_PCM_GUEST_OK`, `HVOS_VIRTIO_SND_PCM_OK`).

### 19.3 Bare-Metal Host Intel AC97 Driver & Focus-Isolated Tab Mixer (`SND_PUMP = 13`)
- **Host AC97 Controller (`crates/kernel/src/host_audio.rs`)**: probes PCI buses `0..8` at boot for Intel 82801AA AC97 (`8086:2415`, or Intel HDA `8086:2668` / null-sink fallback), enables Bus Master + I/O Space, resets the mixer to `48 kHz` 16-bit stereo `0 dB`, and allocates a 32-entry Buffer Descriptor List (`BDL_ENTRIES = 32`) + `64 KiB` DMA buffer once at boot (`zero` runtime frame allocations). `xtask/src/qemu.rs` attaches `-audiodev none,id=snd0 -device AC97,audiodev=snd0` in headless CI gates and auto-selects `pa`/`alsa`/`sdl`/`none` in `live-gui`.
- **Focus-Gated `host_audio_pump`**: invoked via `Hc::DomSetDisk` op `SND_PUMP = 13` (returning 48-byte `HostAudioStats`), `host_audio_pump` drains every domain's `VirtioSnd` ring buffer, submitting **only** the active focused domain's PCM stream to AC97 DMA while silently discarding background domains' audio (`muted_bg_bytes` / `muted_bg_samples` tracked, zero audio leakage). `gui-rootfs.ext4` stages `alsa-lib`, `alsa-utils` (`aplay`), and `/etc/asound.conf` (`defaults.pcm.card 0` + `plug -> hw:0,0`) (`vm-snd-alsa-test` -> `HVOS_VIRTIO_SND_ALSA_OK`).

### 19.4 Live `fbDOOM` ALSA SFX Playback (`vm-audio-test`, Removing `-nosound`)
- `[GUI]` and `[DISP]` domains automatically attach `SND_ATTACH` (`00:08.0`), and live compositor loops (`run_alpine_tabs_live`, `run_alpine_gui_live`) pump `SND_PUMP` for the currently focused tab on every tick.
- `xtask/src/alpine_gui.rs` compiles a pure Linux `<sound/asound.h>` ioctl 16-channel DMX SFX mixer (`FBDOOM_ALSA_SOUND_C` / `i_sound_alsa.c`, opening `/dev/snd/pcmC0D0p` non-blocking at `48 kHz` `S16_LE` stereo) statically into `/usr/bin/fbdoom`, and `hvos_gui=doom` in `xtask/src/iso.rs` removes `-nosound` whenever `/dev/snd/pcmC0D0p` exists (`vm-audio-test` -> `HVOS_REAL_DOOM_AUDIO_ENABLED`, `HVOS_DOOM_AUDIO_OK`, `Ctrl+W` clean close, zero leaked frames).

---

## Chapter 20: Cyber-Druid Aesthetics, Dirty-Rect Scanout Blits & Workstation QOL

### 20.1 Cyber-Druid `32px` Telemetry HUD & Openbox `CyberDruid` Theme
Batch 34 unifies the `hvOS` top bar and Openbox desktop under a high-contrast **Cyber-Druid** palette (`#0B0F17` midnight background, `#00FF00` terminal green, `#06B6D4` cyan, `#A855F7` purple, `#EF4444` crimson, `#F59E0B` amber):
- **32px Compositor Bar & Live HUD (`crates/virtio-modern/src/gpu2d.rs`, `crates/dom0-rt/src/compositor.rs`)**: `BAR_H = 32` renders trust-zone tab pills (`GuiWork` `#06B6D4`, `Vault` `#EF4444`, `Dev` `#A855F7`, `Work` `#00FF00`, `Disposable` `#F59E0B`) with a crisp `2px` active focus outline, `[+ TAB]` button pill, and a collision-guarded right-aligned live telemetry strip (`vCPU:<n> | RAM:<m>MiB | SND:ON|MUTE`) packed via `pack_tab_hud` / `unpack_tab_hud` inside `TabBarReq.hud_telemetry` (`112 B` struct unchanged).
- **Openbox `CyberDruid` Theme & Root Menu (`xtask/src/alpine_gui.rs`, `xtask/src/iso.rs`)**: `gui-rootfs.ext4` stages `/usr/share/themes/CyberDruid/openbox-3/themerc`, `/root/.config/openbox/menu.xml` (`Terminal (xterm)`, `File Manager (PCManFM)`, `Freedoom (E1M1)`, `Reconfigure Openbox`), `/root/.config/openbox/rc.xml`, `/root/.config/openbox/autostart` (`xsetroot -display :0 -solid '#0B0F17'`), and pre-warmed `/var/cache/fontconfig` (`CACHEDIR.TAG` + host `fc-cache`), symlinked in guest `/init` (`vm-theme-hud-test` -> `HVOS_CYBER_DRUID_THEME_OK`, `HVOS_CYBER_DRUID_HUD_OK`).

### 20.2 Dirty-Rect `virtio-gpu` Scanout Optimization & Fast-Path VMEXITs
- **Dirty-Rect Accumulation & Row-Diff Skipping (`crates/virtio-modern/src/gpu2d.rs`)**: `Gpu2d` accumulates `DirtyRect` bounds across `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH`. Incremental updates in `blit_tiled` copy only changed scanout spans and skip identical 1:1 rows against the host framebuffer, while initial attach, viewport resize, and `FOCUS_SET` tab switches call `mark_full_dirty()` for a clean full-viewport repaint (`FOCUS_BLIT_SURFACE = 9`, `FOCUS_PERF_STATS = 10`, 48-byte `PerfStats`).
- **Lock-Free xAPIC `EOI`/`TPR` & `RDTSC` Passthrough (`crates/kernel/src/sched.rs`, `crates/arch-x86_64/src/svm/vmcb.rs`)**: xAPIC `EOI` (`0xFEE0_00B0`) and `TPR` (`0xFEE0_0080`) MMIO accesses execute inline on both BSP and AP without `vlapic_sync` or `DOM_DEV_LOCKS` (`FAST_APIC_EXITS`), and `SvmVcpu::enable_rdtsc_passthrough` clears `W3_RDTSC` and MSRPM `RDMSR 0x10` while keeping `WRMSR 0x10` trapped. `vm-perf-bench` verifies `blit_reduction_pct >= 50` (65% in microbench, 92% in 3-tab showcase) and fast-path exits (`HVOS_PERF_OPT_OK`).

### 20.3 `HidBridge` Shift Release, `[+ TAB]` Launcher, `Ctrl+Shift+V` Paste & `/home` Persistence
- **Guaranteed Modifier Release (`crates/kernel/src/virtio.rs`, `crates/dom0-rt/src/shell.rs`)**: `VirtioInput::release_modifiers` (on `FOCUS_SET`) and `HidBridge::release_held_modifiers` (on compositor hotkeys) emit `EV_KEY value=0` for held `Shift`/`Ctrl`/`Alt`, preventing stuck-Shift inverted keys in `Xorg`/`xterm` (`HVOS_PERF_SHIFT_OK`).
- **Interactive `[+ TAB]` Launcher (`FOCUS_DRAW_LAUNCHER = 11`)**: pressing `Ctrl+N` or clicking `[+ TAB]` renders a centered `#0B0F17` modal (`render_tab_launcher`) with `[1] Work (CLI)`, `[2] Vault (Air-Gapped)`, `[3] Gui (X11 Desktop)`, `[4] Disp (Freedoom)`, and `[Esc] Cancel`, spawning tabs directly without leaving the desktop.
- **Policy-Gated `Ctrl+Shift+V` Paste & Persistent `/home`**: `Ctrl+Shift+V` checks `qrexec` policy + `CAP_CLIPBOARD_IN` (`0x4`), logs `[sec-audit]` allow/deny, and types sanitized ASCII into the focused guest's `HidBridge` keyboard stream. Persistent `[GUI]` tabs bind-mount `/mnt/nvme/home` onto `/home` (`vm-qol-test` -> `HVOS_WORKSTATION_QOL_OK`, `vm-alpine-desktop --showcase-test` -> `HVOS_SHOWCASE_WORKSTATION_OK`, zero leaked frames).

---

## Chapter 21: Bootable UEFI/BIOS USB Packaging, Q35/OVMF Bring-Up & Bare-Metal Safeguards

### 21.1 Hybrid UEFI + Legacy BIOS USB Image Builder (`cargo xtask build-usb`)
Pure-Rust GPT + FAT32 ESP writer (`xtask/src/usb.rs`) packaging `BOOTX64.EFI`, `limine.conf`, `hvos-kernel`, `dom0.elf`, and `gui-rootfs.ext4` alongside a 1 MiB `limine bios-install` BIOS Boot Partition.

### 21.2 LBA 0 `HVOSNVME` Safe-Probe Guard (`nvme-format-hvos`)
Fail-safe LBA 0 signature check (`crates/kernel/src/nvme.rs`) locking unformatted physical NVMe drives read-only (`safe_ro = true`, `-EPERM`) until unlocked via `nvme-format-hvos --confirm`.

### 21.3 UEFI `XSDP` / ACPI `MCFG` PCIe ECAM, HPET/CPUID TSC Calibration & Post-GUI `i8042` Recovery
Parses ACPI 2.0 `XSDP`/`MADT`/`MCFG`/`HPET`, scans PCIe buses `0..8` via ECAM MMIO, calibrates invariant TSC via CPUID `0x15`/`0x16` -> HPET -> PIT (`HVOS_TSC_CAL_OK`), and resets PS/2 state on return from `alpine-gui`.

### 21.4 Live Hardware Diagnostics (`hw-report`) & Q35 + OVMF UEFI Gate
`hw-report` (`FOCUS_HW_REPORT = 13`) and `scripts/gate-35.3.sh` validate OVMF UEFI boot on QEMU Q35 (`-smp 4 -m 2048M`) with `[GUI]` + `[VAULT]` + `fbDOOM` and zero leaked frames.

---

## Chapter 22: Lock-Free Per-CPU Flight Recording (`hv-trace`) & Sustained Audio/Compositor Stability

### 22.1 Per-CPU Lock-Free Flight Recorder (`hv-trace`, `crates/kernel/src/trace.rs`)

Observability inside a bare-metal hypervisor is challenging: print-based logging perturbs timing, and ring-buffer locks can deadlock on the very paths being debugged. Batch 36 introduces a **lock-free per-CPU flight recorder** with zero heap allocation and no locks in the hot path.

**Design goals:**
- **Zero allocation**: fixed-size `[TraceEvent; 2048]` per CPU (16 CPUs max), statically initialized in `.bss`.
- **Lock-free hot path**: single `AtomicU64::fetch_add(Relaxed)` per record; no mutexes, no spinlocks.
- **Flight recorder semantics**: ring wraps naturally (overwrites oldest); no drops on the hot path.
- **Panic dump**: automatic last-64-entries-per-CPU dump on kernel panic via `trace::panic_dump()`.
- **Dom0 inspection**: `hv-trace [dump|clear|stats]` command via `Hc::DomSetFocus` sub-ops `FOCUS_TRACE_DUMP = 14` and `FOCUS_TRACE_CLEAR = 15`.

**`TraceEvent` (24 bytes, `#[repr(C)]`):**
```
tsc: u64           // invariant TSC at record time
dom_id: u16        // domain that generated the event
vcpu_id: u8        // vCPU within the domain
cpu_id: u8         // physical host CPU that recorded the event
kind: u16          // TRACE_VMEXIT=1, TRACE_HYPERCALL=2, TRACE_VIRTIO_SND_TX=3,
                   // TRACE_SND_PUMP=4, TRACE_GPU_BLIT=5, TRACE_IRQ_INJECT=6, TRACE_FAULT=7
flags: u16         // event-specific (e.g., VMEXIT exit_code, hypercall number)
arg0: u32          // first argument (meaning depends on kind)
arg1: u32          // second argument
```

**Recorded event kinds (card 36.0):**
| Kind | Constant | Recorded by | Payload |
|------|----------|-------------|---------|
| 1 | `TRACE_VMEXIT` | `sched.rs` on every `VMRUN` exit | `flags=exit_code`, `arg0=info1`, `arg1=info2` |
| 2 | `TRACE_HYPERCALL` | `hypercall.rs` on every `VMMCALL` | `flags=hc_num`, `arg0=arg0`, `arg1=arg1` |
| 3 | `TRACE_VIRTIO_SND_TX` | `virtio_snd.rs::service_tx` | `arg0=bytes`, `arg1=frames` |
| 4 | `TRACE_SND_PUMP` | `host_audio.rs::host_audio_pump` | `flags=focused_dom`, `arg0/1=bytes_submitted` |
| 5 | `TRACE_GPU_BLIT` | `gpu2d.rs::blit_tiled` | `flags=force_full`, `arg0=pixels` |
| 6 | `TRACE_IRQ_INJECT` | `sched.rs::deliver_virq` | `flags=vector`, `arg0=target_vcpu` |
| 7 | `TRACE_FAULT` | `sched.rs` on #PF/#GP/etc. | `flags=vector`, `arg0=error_code`, `arg1=rip` |

**Hot path (no branches, no allocation):**
```rust
pub fn record(dom_id: u16, vcpu_id: u8, kind: u16, flags: u16, arg0: u32, arg1: u32) {
    let cpu_idx = current_cpu_idx();
    let ring = &CPU_RINGS[cpu_idx];
    let tsc = unsafe { core::arch::x86_64::_rdtsc() };
    let head = ring.head.fetch_add(1, Ordering::Relaxed);
    let idx = (head as usize) & RING_MASK;
    unsafe { (*ring.buffer.get())[idx] = TraceEvent { tsc, dom_id, vcpu_id, cpu_id: cpu_idx as u8, kind, flags, arg0, arg1 }; }
    ring.total_recorded.fetch_add(1, Ordering::Relaxed);
}
```

**Dom0 commands (`hv-trace`):**
- `hv-trace stats` — prints per-CPU `(head, total_recorded, total_dropped)` via `FOCUS_TRACE_DUMP` with count=0 (headers only).
- `hv-trace dump` — dumps last 64 entries per active CPU to serial console.
- `hv-trace clear` — zeros all ring heads and counters via `FOCUS_TRACE_CLEAR`.

All three return `HVOS_TRACE_OK` with the number of CPUs touched.

### 22.2 `virtio-snd` TX Ring Backpressure & Sample-Drop Semantics (Card 36.1)

Guest PCM playback in `VirtioSnd` drains the guest's `tx` virtqueue into a **bounded 64 KiB per-domain circular ring buffer** (`SND_RING_CAP = 65536`). The producer is the guest (via `service_tx` on `VMRUN` kicks/ticks); the consumer is the host audio pump (`SND_PUMP = 13`, `host_audio_pump`), which runs on every scheduler tick for the focused domain.

**Backpressure problem:** If the host audio DMA (AC97 BDL) cannot keep up — e.g., under heavy `virtio-gpu` dirty-rect blits or VMEXIT storms — the ring buffer fills. Blocking the guest `tx` path would stall the guest's ALSA `snd_pcm_writei`, causing XRUNs and audible glitches.

**Solution (card 36.1):**
- `VirtioSnd::service_tx` **always completes TX descriptors** immediately (returning `VIRTIO_SND_S_OK`), even when the ring is full.
- On full ring: **drop oldest samples** (advance ring `read_idx`), record a `TRACE_VIRTIO_SND_TX` event with the dropped byte count, and write the new samples into the freed space.
- This guarantees the guest ALSA stream never blocks on the hypervisor; the worst case is inaudible sample drops under sustained overload, not XRUNs.

**AC97 BDL index advancement fix:** The host AC97 driver (`host_audio.rs`) submits DMA descriptors from the ring buffer. Under load, the BDL `next` index must advance atomically even when `SND_PUMP` runs concurrently with `virtio-gpu` blits and VMEXIT fast-paths. Card 36.1 hardens the AC97 submit loop so the BDL pointer never stalls, preventing DMA underruns that would manifest as `ESTRPIPE` XRUNs in the guest.

**Result:** `vm-snd-pcm-test` and `vm-audio-test` verify guest PCM frames reach the host DMA. `vm-fbdoom-soak-test` (25 seconds of live `fbDOOM` gameplay with movement/fire inputs) validates sustained playback with zero XRUNs and zero leaked frames (`HVOS_FBDOOM_SOAK_OK`, `nvme_flushes=0`).

### 22.3 `fbDOOM` 25-Second Sustained-Playback Stability (Card 36.1)

`fbDOOM` (`freedoom1.wad`, 28.8 MiB) runs as an ephemeral `[DISP]` tab (`hvos_gui=doom`) with `SND_ATTACH` + `DISK_ATTACH_GUI_RO`. The static Linux `evdev` + ALSA DMX mixer (`i_sound_alsa.c`) opens `/dev/snd/pcmC0D0p` non-blocking at 48 kHz S16_LE stereo and submits SFX frames on every weapon fire / movement event.

**Stability challenges fixed in card 36.1:**
- **ALSA XRUN recovery**: `VirtioSnd::handle_pcm_ctrl` permits `Idle -> Prepared` transition once stream parameters are negotiated (`rate_hz != 0`), allowing `snd_pcm_prepare`/`resume` after `EPIPE`/`ESTRPIPE` without re-sending `SET_PARAMS`.
- **Host AC97 DMA pacing**: `host_audio_pump` submits at most one BDL period per call, rate-limited by the AC97 controller's sample clock, avoiding buffer overruns.
- **Focus-gated pump**: only the focused domain's PCM reaches AC97 DMA; background tabs' samples are counted (`muted_bg_bytes`, `muted_bg_samples`) and discarded, preventing audio leakage across trust zones.

**Verification:** `vm-fbdoom-soak-test` runs `fbDOOM` for ~25 seconds, injects sustained `WASD` + `Ctrl` (fire) via `HidBridge`, pumps `SND_PUMP` every tick, and asserts:
- `HVOS_REAL_DOOM_AUDIO_ENABLED` (ALSA device opened)
- `HVOS_DOOM_AUDIO_OK` (non-zero PCM frames reach host DMA)
- `HVOS_FBDOOM_SOAK_OK` (process stays alive for duration)
- `mem: free=` before == after, `nvme_flushes=0` (disposable tab)

### 22.4 Multi-Tab Torture & Rapid Focus Churn (`vm-torture-test`, Card 36.2)

Card 36.2 introduces the ultimate stress gate: **`vm-torture-test`**, which spawns 4 concurrent tabs and subjects them to pathological focus switching and lifecycle churn while recording the flight recorder for anomalies.

**Test scenario (`crates/dom0-rt/src/shell.rs::cmd_vm_torture_test`):**
1. **Spawn 4 tabs**: `[GUI]` (2 vCPU, 256 MiB, Xorg + SND_ATTACH), `[VAULT]` (1 vCPU, 64 MiB, air-gapped, SND_ATTACH), `[DISP]` (1 vCPU, 64 MiB, fbDOOM + SND_ATTACH), `[WORK]` (1 vCPU, 64 MiB, CLI + SND_ATTACH).
2. **Boot all tabs** to `HVOS_TORTURE_BOOT_OK` (wait for first scanout flush from each).
3. **20 rapid focus cycles**: `Ctrl+1` → `Ctrl+2` → `Ctrl+3` → `Ctrl+4` (each cycle = 4 `TabSelect` ops via `HidBridge`), pumping `SND_PUMP` and injecting keyboard/pointer events on every focus switch.
4. **5× close/reopen churn**: `Ctrl+W` closes `[DISP]`, `tab-open disp doom` reopens it; `Ctrl+W` closes `[WORK]`, `tab-open work cli` reopens it. Repeat 5 times.
5. **Flight recorder inspection**: `hv-trace stats` → verify **zero `TRACE_FAULT` (kind=7) entries** across all CPUs.
6. **Teardown**: close all tabs, verify `mem: free=` before == after (`HVOS_TORTURE_STRESS_OK`).

**What this catches:**
- `TRACE_FAULT` events would indicate double faults, page faults on invalid addresses, or #GP on bad hypercall arguments — all of which would be silent without the flight recorder.
- Frame leaks across tab close/reopen cycles (dom0 `TabSession::tab_close` / `tab_open` must reclaim every frame, grant page, VMCB, and virtio ring).
- Audio glitches under focus churn (the backpressure fix in 22.2 is stress-tested here).
- VMEXIT storm handling (20 focus cycles × 4 tabs × GPUIRQ/INPUT/NET events = thousands of VMEXITs).

**Gate:** `scripts/gate-36.2.sh` runs under KVM Q35 `-smp 4 -m 2048M` and asserts `HVOS_TORTURE_STRESS_OK` with zero leaked frames and zero `TRACE_FAULT` entries in the trace dump.

---

## Chapter 23: Hypervisor-Gated Cross-Domain Clipboard & Inter-VM File Diode

Chapter 23 (Batch 37, `v2.8.0`) closes the trust-boundary story begun in Chapter 13: where Batch 27's `dom0`-mediated clipboard (Chapter 13) moved bytes via `virtio-vsock` through `dom0` RAM, Batch 37 moves the *policy* into the hypervisor itself — a **globally-staged cross-domain clipboard** (`Hc::DomClipboardOp = 47`) with a trust-zone ACL matrix and single-use latch/paste semantics, a `dom0` **hotkey broker** (`Ctrl+Shift+C`/`Ctrl+Shift+V`/`Ctrl+Shift+X`) with zero-on-consume memory hygiene, and a **chunked inter-VM file diode** (`Hc::DomFileDiodeOp = 48`) with path sanitization and SHA-256 verification.

### 23.1 Trust-Zone Clipboard Policy Matrix & Single-Use Latch/Paste Semantics (Card 37.0)

Batch 37 introduces a **hypervisor-global clipboard staging buffer** (`crates/kernel/src/clipboard.rs`) with a per-domain private staging slot and a single global slot. Unlike Batch 27's `Hc::DomClipboard` (vsock `pull`/`push` relays through `dom0`), `Hc::DomClipboardOp` stages the payload in hypervisor-owned memory and *enforces the policy in the hypervisor* on every `PASTE`.

**`Hc::DomClipboardOp = 47` (dom0-only) — `ClipboardOp` state machine:**
| Value | Constant | Description |
|-------|----------|-------------|
| 0 | `CLIPBOARD_COPY` | Stage `len` bytes into `src_dom_id`'s private slot (max 64 KiB, zero-padded on clear). |
| 1 | `CLIPBOARD_LATCH` | Promote a source domain's staged buffer into the global slot with `src_dom_id` + `src_zone` metadata. |
| 2 | `CLIPBOARD_PASTE` | Copy the global buffer into the target's receive buffer **only** if a single-use paste token was granted for `(src_zone -> dst_zone)`; clears the global buffer immediately on consumption. |
| 3 | `CLIPBOARD_WIPE` | Zeroes the global slot and every per-domain staging buffer. |
| 4 | `CLIPBOARD_STATS` | Returns byte length, `src_dom_id`, `src_zone`, latch/paste/deny counters via a 48-byte `ClipboardStats`. |

**Trust zones** (`TrustZone::Work` 0, `Vault` 1, `Disposable` 2, `Dev` 3) drive the ACL:
- Same-zone paste is always allowed.
- `WORK` ↔ `VAULT` (upgrade/downgrade) is allowed.
- `DEV` → `VAULT` is allowed (backbone move).
- `DISPOSABLE` → `VAULT` requires the `CLIPBOARD_ALLOW_DOWNGRADE_UPGRADE` override flag (bit 48 of the packed `r10`), otherwise denied (`-EPERM`).
- Cross-zone read without a latch (empty global buffer) → `-ENOENT`.
- A second `PASTE` without re-latch → `-ENOENT` (the global buffer auto-wipes on consumption).

Every clipboard operation emits a `TRACE_CLIPBOARD = 8` flight-recorder event recording `(op, src_dom_id, dst_dom_id, result_code)`, auditable alongside Batch 36's `hv-trace`.

### 23.2 `dom0` Hotkey Broker (`Ctrl+Shift+C` / `Ctrl+Shift+V`) & Zero-On-Consume Memory Hygiene (Card 37.1)

Card 37.1 wires the hypervisor clipboard state machine into the compositor `HidBridge` hotkey router (`crates/virtio-modern/src/input.rs` `Hotkeys`):

- **`Ctrl+Shift+C` → `KeyAction::ClipCopy`**: pulls the focused guest's `clip_out` buffer (`Hc::DomClipboard` `CLIP_PULL`, vsock port 1235) into dom0 RAM, `CLIP_OP_COPY`-s it into the domain's private slot, then `CLIP_OP_LATCH` promotes it with `src_zone = trust_zone.abi_zone()`. The status-bar badge updates to `[CLIP: <ZONE> <N>B]` (zone codes `0=WORK`, `1=VAULT`, `2=DISP`, `3=DEV`). Payload bytes never reach an unfocused domain — they transit only `dom0` RAM and hypervisor staging buffers.
- **`Ctrl+Shift+V` → `KeyAction::ClipPaste`**: authorizes a single-use paste via `CLIP_OP_PASTE` with `(max_len | (dst_zone << 40))` in `r10`. The hypervisor enforces the trust-zone ACL and auto-wipes the global buffer on consumption; a second paste without re-latch returns `-ENOENT`. `dom0` types the sanitized text into the focused guest and clears the badge.
- **`Ctrl+Shift+X` → `KeyAction::ClipWipe`**: immediately zeroes the global clipboard and every per-domain staging buffer via `CLIP_OP_WIPE`, resetting the badge.

The **zero-on-consume memory hygiene** guarantee is the linchpin: consumption (`PASTE`) and `WIPE` both `write_volatile`-zero the staging bytes *before* returning, so a cross-zone read can never re-derive a prior payload, and the `mem: free=` count returns to baseline with zero leaked frames.

`dom0> clipboard status|wipe` exposes the state (`CLIP_OP_STATS` / `CLIP_OP_WIPE`), and the guest helper `/bin/hvos-clip copy|paste` bridges the vsock clipboard channel. `vm-clipboard-hotkey-test` drives the broker end-to-end with three 1 MiB flat domains (`[WORK]`, `[VAULT]`, `[DISP]`): `[WORK]` stages a 25-byte sentinel, `Ctrl+Shift+C` latches it (`Work` zone), `[DISP]` cannot read it (`-EPERM` without consuming the buffer), focus switches to `[VAULT]`, `Ctrl+Shift+V` delivers the exact sentinel and auto-wipes, `Ctrl+Shift+X` zeroes the counters — `HVOS_CLIPBOARD_HOTKEY_OK`, zero leaked frames.

### 23.3 Chunked Inter-VM File Diode (`/Incoming/<src>/`), Path Sanitization & SHA-256 Verification (Card 37.2)

Card 37.2 adds a **`qvm-copy`-style one-way file diode** (`crates/kernel/src/diode.rs`) for transferring files between VMs with the destination's trust zone enforced in the hypervisor. A single bounded **256 KiB staging slot** (`DIODE_STAGING_MAX`, spinlock, `no_std`) holds the payload bytes, a sanitized filename, source/destination domain ids, source/destination trust zones, and the SHA-256 digest of the payload.

**`Hc::DomFileDiodeOp = 48` (dom0-only) — `FileDiodeOp` state machine:**
| Value | Constant | Description |
|-------|----------|-------------|
| 0 | `DIODE_STAGE` | Stages payload + filename + src/dst metadata from a 168-byte `DiodeStageReq`; computes SHA-256. Returns byte length. |
| 1 | `DIODE_AUTHORIZE` | Records the explicit `dom0` authorization required for `WORK -> VAULT` (and `DEV -> VAULT`) backbone moves. |
| 2 | `DIODE_RECEIVE` | Verifies SHA-256, copies the payload to the receive buffer, single-use wipes. Returns byte length. |
| 3 | `DIODE_WIPE` | Unconditionally zeroes the staging buffer and resets counters. |
| 4 | `DIODE_STATS` | Returns a 60-byte `DiodeStats` (byte_len, src/dst ids/zones, stage/receive/deny counts, SHA-256 digest). |

**Path sanitization:** the destination path is reconstructed as `/Incoming/<src>/<basename>` — the source domain id is trusted only as a directory component, and the filename is reduced to its sanitized basename (no `..`, no separators, no NUL), so a malicious source cannot escape the destination's `Incoming` tree.

**Directional trust-zone ACLs (enforced on receive):**
- Same-zone transfers are always allowed.
- `WORK -> VAULT` (and `DEV -> VAULT` backbone) require `DIODE_AUTHORIZE`.
- `DISPOSABLE -> VAULT` is denied (`-EPERM`) unless `DIODE_ALLOW_DISPOSABLE_TO_VAULT` (`--force-override`) is supplied.
- An unprompted cross-domain read (destination mismatch or empty slot) is denied (`-EPERM`/`-ENOENT`).

Every diode operation emits a `TRACE_DIODE = 9` event (mirroring `TRACE_CLIPBOARD`). **SHA-256** is a pure `no_std` FIPS 180-4 implementation (`hv_abi::sha256`, streaming `Sha256` state) shared by the kernel (`diode.rs`) and `dom0` (`shell.rs`) so digests match end-to-end; a successful `DIODE_RECEIVE` verifies the digest, copies, and zeroes the staging buffer (`write_volatile`/`write_bytes`) — single-use delivery.

`dom0> send-file <src> <dst> <path> [--force-override]` stages a transfer; `vm-file-diode-test` drives the full policy proof (`HVOS_FILE_DIODE_OK`); guest helpers `/usr/local/bin/hvos-send`/`hvos-recv` perform atomic `.part` → `rename` into the target with mode `0600`.

### 23.4 Adversarial Testing & `hv-trace` Policy Audit Coverage

Batch 37's gates are adversarial by construction, exercising the *negative* paths, not just the happy path. `clipboard-policy-test` (gate-37.0), `vm-clipboard-hotkey-test` (gate-37.1), and `vm-file-diode-test` (gate-37.2) each assert:

- **Unprompted cross-domain reads are denied** (`-EPERM`/`-ENOENT`) *without consuming* the staged buffer.
- **Single-use delivery**: a second `PASTE`/`RECEIVE` without re-latch/re-stage returns `-ENOENT`.
- **Privilege-boundary denials** are logged to the security audit ring (`[sec-audit]`) and the flight recorder (`TRACE_CLIPBOARD`/`TRACE_DIODE`), so `hv-trace dump` can reconstruct *why* a transfer was blocked.
- **Zero leaked frames**: `mem: free=` before == after on every gate.
- **Zero `TRACE_FAULT` entries**: no double faults, bad-address page faults, or bad-hypercall `#GP` during the entire lifecycle.

`scripts/gate-37.3.sh` is the `v2.8.0` closeout gate: it runs `cargo test -p hv-abi` and `cargo test -p xtask`, builds the `--dom0-shell` ISO, then drives the full Batch 37 lifecycle (`clipboard-policy-test`, `vm-clipboard-hotkey-test`, `vm-file-diode-test`, `clipboard status`) in a single KVM Q35 `-smp 4` run, asserting all three `HVOS_*_OK` markers, `mem: free=` before == after, and zero `TRACE_FAULT` entries.

## Chapter 24: VM Snapshots, Checkpoint/Restore & Dirty-Page Live Migration

Chapter 24 (Batch 38, `v2.9.0`) adds the ability to freeze a running VM to disk and resume it byte-for-byte later — and to migrate it across hosts by shipping only the pages that changed since the last checkpoint.

### 24.1 Snapshot / Dirty-Page ABI (Card 38.0)

**`Hc::DomSnapshotOp = 49`** (dom0-only) is the single new hypercall; `TRACE_SNAPSHOT = 10` is its flight-recorder event kind. `SnapshotOp` carries six operations (`SnapQuiesce`, `SnapResume`, `SnapCapture`, `SnapRestore`, `SnapDirtyArm`, `SnapDirtySync`) and the image format is a single contiguous buffer: an 88-byte `SnapshotHeader` (magic `HVSNAP01`, version `1`, offsets, post-header SHA-256), `vcpu_count × VcpuSnapshotState` (288 B), then `mem_pages × 4 KiB` guest RAM in GPA order.

### 24.2 Capture & Verified Restore (Card 38.1)

`SnapCapture` serializes the paused domain's VMCB architectural state + software GPR frame + LAPIC/MSRs + GPA-ordered RAM and computes the digest over the post-header payload. `SnapRestore` recomputes the digest **before** allocating a single frame (tamper → `-EINVAL`, zero leaks), then builds a fresh domain, hydrates vCPU + RAM, and resumes it from the exact checkpointed `RIP`/`RSP` — proven by the restored domain printing the *next* counter tick (`d2` `l` → `d3` `m`).

### 24.3 Persistent `dom0` Store & NPT Dirty-Page Migration (Card 38.2)

Snapshots persist to `persist0` behind a sector-0 `HVOSNAPST01` superblock directory (`vm-save`/`vm-restore`/`vm-snapshots`). Because AMD NPT has no hardware dirty bit, dirty tracking is **write-protect based**: `SnapDirtyArm` clears the `RW` bit on every RAM leaf, `snapshot::on_write` harvests the ensuing write-NPF (mark dirty → restore RW → re-execute; one fault per page per round), and `SnapDirtySync` returns the one-bit-per-page bitmap and re-arms. `vm-migrate-test` proves incremental migration ships only the mutated subset (`dirty_pages=5 total_pages=256`).

### 24.4 Workstation UX Polish & `v2.9.0` Closeout (Card 38.3)

Bare `vm-alpine-desktop` now defaults to the live Xorg/Openbox GUI workstation (`run_alpine_gui_live`) when NVMe + `gui-rootfs` are present, with `--term` selecting the legacy 2-pane split; a `dom0` boot-splash (`Booting [<label>] desktop...`, `FOCUS_DRAW_SPLASH`) fills any tab that has not flushed a GPU scanout yet; compact hotkey hints render on the right side of the Cyber-Druid HUD; and closing `Tab 3 [DISP]` returns focus to `Tab 1 [GUI]` rather than the adjacent pane. `scripts/gate-38.3.sh` drives the entire Batch 38 lifecycle (`vm-save` → `vm-snapshots` → `vm-restore` → `snapshot-abi-test` → `vm-snapshot-test` → `vm-migrate-test`) in one KVM run, then the full Batches 33–38 regression suite, all gated on `mem: free=` before == after and zero `TRACE_FAULT` entries.

### 24.5 Xorg Module Resolution, Halted-Tab Splash & `v2.9.0` Baseline Refresh (Card 38.4)

The `[GUI]` tab's `Xorg :0` died with `Failed to load module "modesetting"/"fbdev"/"evdev"` + `no screens found` — but *not* because the modules were absent: `gui-rootfs.ext4` already carried `modesetting_drv.so`/`fbdev_drv.so`/`evdev_drv.so`/`libglx.so`. The guest `/init` only symlinked `/usr/lib -> /mnt/gui/usr/lib` when `/usr/lib` did not already exist, which held on the 16 MiB `term-rootfs` (no `/usr/lib`) but not on the `vm-alpine-desktop` Alpine rootfs (A populated `/usr/lib` of musl/ssl libraries with no `xorg/`), so `/usr/lib/xorg/modules` — Xorg's compiled-in `ModulePath` — never resolved. The fix makes `/init` scan `/dev/vd*` (rather than assume `/dev/vdb`) for the read-only volume carrying `/usr/bin/Xorg` + `/usr/lib/xorg/modules`, mount it read-only at `/mnt/gui`, and **always** `mount --bind /mnt/gui/usr/lib/xorg` onto `/usr/lib/xorg` (fallback `ln -sf` of `modules/`); `GUI_PKGS` gains `xf86-input-libinput` + `libinput` so `libinput_drv.so` is also present, and `tab_open_custom`'s `is_gui_profile` matches the real-Xorg cmdlines so those paths force the Alpine rootfs instead of silently falling back to `term-rootfs`. For UX, `SplashReq` reuses a `_pad` byte as `halted` and `render_boot_splash` renders `[<label>] domain halted (check serial log)` when a tab's guest reached `Dying` with zero GPU flushes, so a dead tab never leaves a stale "Booting ...". `scripts/gate-38.4.sh` boots `vm-real-xorg-test` under KVM q35 `-smp 4 -m 1536M` with `persist0` + `gui0` + `nvme0` attached and asserts `HVOS_REAL_XORG_SESSION_OK` (`driver=modesetting`) + non-zero `[GUI]` scanout, `mem: free=` before == after, and zero `TRACE_FAULT`; `gate-35.3` and `gate-33.4` re-run clean, and `handoff-baseline`/`v2.9.0` are refreshed onto the clean commit.

## Chapter 25: The `hvpkg` Package & Template Bundle Manager (`v3.0.0`)

Chapter 25 (Batch 39, `v3.0.0`) turns hvOS into a *package-and-template* platform: a Qubes-style `hvpkg` manager that ships verified, trust-zone-scoped guest payloads as signed bundles, installs them behind an automatic checkpoint so any install can be rolled back, promotes a sandboxed work product from a disposable `[DISP]` domain into a `[WORK]` domain, and makes the disposable desktop a clean Alpine/Openbox session rather than a Doom demo.

### 25.1 Package Manifest ABI (`Hc::DomPkgOp = 50`, Card 39.0)

`hvpkg` is anchored by one new hypercall, `Hc::DomPkgOp = 50` (dom0-only), backed by a fixed 64-entry kernel registry keyed by `(owner_dom_id, name)` that stores **manifest metadata only** — name, version, `allowed_zones_mask`, payload length, SHA-256 — never the payload bytes. `PkgOp` carries `Register`/`Query`/`Verify`/`Audit`/`Remove`; `PkgHeader` (104 B, magic `HVPKG01\0`, version 1) holds a `name[32]`, `pkg_version[16]`, and a `sha256[32]` that covers exactly `payload_len` (≤ `PKG_PAYLOAD_MAX`) bytes. The `allowed_zones_mask` (`PKG_ZONE_WORK|DISP|ALL`) names which trust zones may install a manifest; `TrustZone::Dev` deliberately has no package bit, so a driver domain can never be authorized. Every call emits a flight-recorder `TRACE_PKG = 11` event, and `dom_destroy` drops the destroyed domain's entries (`pkg::cleanup_domain`). `pkg-abi-test` exercises the whole surface (register → query → verify → audit → bad-magic/tampered `-EINVAL` → zone denial `-EPERM` → remove → cleanup) with zero leaked frames.

### 25.2 `dom0> hvpkg` CLI, Repository & Pre-install Checkpoints (Card 39.1)

The `hvpkg` CLI routes `search` / `list [dom_id]` / `install <dom_id> <pkg>` / `rollback <dom_id> <pkg>` over a deterministic in-ROM catalog (`crates/dom0-rt/src/pkg_repo.rs`: `hvpkg-hello` WORK|DISP, `hvpkg-diag` WORK, and a `hvpkg-broken` fixture whose digest is deliberately corrupted). Because `dom0` has no TCP/HTTP client stack, it reads the catalog from ROM, while the xtask `HttpResponder` still serves `/pkg/index` and `/pkg/<name>-<ver>.hvpkg` so the repository surface exists for richer clients. `install` validates magic / zone ACL / SHA-256 **entirely in dom0 before any mutating hypercall**, then captures an automatic pre-install `HVSNAP01` checkpoint (`SnapQuiesce` + `SnapCapture`), `DomPkgOp(Register)`s the manifest, and stages the verified payload through the File Diode. `rollback` restores that checkpoint (`SnapRestore`) and removes the registry entry. A rejected install mutates nothing (`Audit.registered == 0`).

### 25.3 Offline `persist0` Bundle Cache & `[DISP]`→`[WORK]` Promotion (Card 39.2)

`hvpkg cache <pkg>` persists a magic-headered `HVPKGCACHE01` directory + `HVPKG01` bundle record to a dedicated `persist0` LBA range (sector 40_000, clear of the `vm-save`/`vm-restore` snapshot store), and `hvpkg install --offline` re-reads + re-verifies it with a hard `-ENOENT` when absent. `hvpkg promote <src> <dst> <pkg>` enforces a Qubes-style cross-zone sandbox promotion: the source must resolve to `[DISP]` (its `DomCaps` exact-match the canonical Disposable mask) with `<pkg>` registered, and the destination must resolve to `[WORK]` with `<pkg>` in `allowed_zones_mask`; success runs the same pre-install snapshot + File-Diode stage + `Register` on the destination, while promoting into `[VAULT]` (or a `DISP`-only package) is rejected `-EPERM` before the target is touched at all.

### 25.4 Clean Disposable `[DISP]` Desktop via `Ctrl+N` (Card 39.3)

The `Ctrl+N` `[+ TAB]` launcher's `[4] Disp` entry now opens a clean **ephemeral Alpine/Openbox `[DISP]` desktop** — `Xorg :0` + `Openbox` + `xterm` + `PCManFM` on `TrustZone::Disposable`, with `gui-rootfs.ext4` on `/dev/vdb`, `virtio-snd` attached, zero `persist0`/NVMe writeback, and clean `Ctrl+W` teardown that returns focus to `Tab 1 [GUI]` — instead of the old `fbDOOM` default. The choice is gated on `gui_workstation_available()` (persist0 + read-only `gui-rootfs` attached), falling back to `fbDOOM` when the GUI host is absent; explicit `doom-tab` / `Ctrl+Shift+D` and the `fbdoom` test commands still spawn `fbDOOM` directly and are untouched.

### 25.5 End-to-End Gate, Regression & `v3.0.0` Closeout

`scripts/gate-39.3.sh` runs the entire Batch 39 lifecycle in a **single** KVM q35 `-smp 4` session — `pkg-abi-test` → `hvpkg-install-test` → `hvpkg-sandbox-test` — asserting `HVOS_PKG_ABI_OK`, `HVOS_HVPKG_INSTALL_OK`, `HVOS_HVPKG_SANDBOX_OK`, `mem: free=` before == after, and zero `TRACE_FAULT` entries. The closeout also repaired a Batch 39.2 regression where `hvpkg-install-test`'s flat test domain defaulted to `CAP_ALL` (which `domain_zone` maps to `Dev`, not installed in `hvpkg-hello`'s WORK|DISP mask) and was rejected `-EPERM` — the test now pins its domain to the canonical `[WORK]` caps. The full regression suite (`gate-39.0/39.1/39.2/39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, plus `hv-abi`/`virtio-modern`/`xtask` unit tests and `cargo fmt --all --check`) passes with zero leaked frames, and the annotated tag `v3.0.0` closes out Batches 0–39.

## Chapter 26: Real `.hvpkg` Application Bundles & the Guest Unpack Agent (`v3.1.0`)

Chapter 26 (Batch 40, `v3.1.0`) graduates `hvpkg` from fixed in-ROM test fixtures into an end-to-end Linux application delivery pipeline — real `.hvpkg` bundles that a host tool packs deterministically, `dom0` streams through a multi-chunk file diode into an extended `persist0` offline cache, a guest-side agent re-verifies and unpacks, and a curated daily-driver catalog (`htop`/`curl`/`nano`/`tmux`) exposes to both the live `HttpResponder` repository and the fully-offline `hvpkg` cache.

### 26.1 Host Bundle Builder (`cargo xtask pack-hvpkg`, Card 40.0)

`cargo xtask pack-hvpkg --name <pkg> --version <ver> --zones <work,disp,vault> --format raw|tar.gz|apk [--run-hook] --input <path> --out <out.hvpkg>` (and `--verify <file.hvpkg>`) builds a deterministic `HVPKG01` bundle — a 104-byte `PkgHeader` whose `flags` encode `PKG_FMT_RAW`/`PKG_FMT_TAR_GZ`/`PKG_FMT_APK` in bits `0..=3` and `PKG_FLAG_RUN_HOOK` in bit `4`, followed by the payload whose SHA-256 is computed by `openssl dgst`. A directory `--input` is archived into a byte-reproducible `.tar.gz` (sorted entries, zeroed mtime/uid/gid/uname/gname, `mtime=0` gzip), so two runs over the same tree `cmp` identical. `--verify` re-parses and re-checks magic/version/zones/length/digest before accepting a bundle.

### 26.2 Multi-Chunk File-Diode Streaming & Extended `persist0` Cache (Card 40.0)

Because the inter-VM file diode is a single bounded staging slot, a multi-kilobyte bundle is streamed as sequential 4 KiB chunks (`hvpkg_stream_diode`), each `DOM_DIODE_STAGE`→`RECEIVE` round framed by the diode filename `chunk-<seq>/<total>`, with whole-bundle SHA-256 verification against the manifest before streaming and a byte-for-byte read-back per chunk. The multi-chunk bundle cache lives at `persist0` LBAs `40_100..=42_148` (magic `HVPKGCACHE02`), disjoint from the `HVOSNAPST01` snapshot store and the small `HVPKGCACHE01` cache, so a large bundle never clobbers a checkpoint.

### 26.3 Guest `/sbin/hvpkg-agent` Unpack & Offline `apk` Installer (Card 40.1)

Inside `[WORK]`/`[DISP]` Alpine guests, `/sbin/hvpkg-agent` polls the vsock inbox for `.meta`/`chunk-<seq>`/`.end` frames, reassembles the `PkgHeader` + payload, verifies the `HVPKG01` magic and re-computes the SHA-256 against the header digest *before* extracting, then unpacks `PKG_FMT_TAR_GZ` overlays into `/` (running `/usr/share/hvpkg/<name>/post-install.sh` when the hook flag is set) or installs `PKG_FMT_APK` payloads offline (`apk add --repositories-file=/dev/null --allow-untrusted --no-network`). A successful install prints `HVPKG_GUEST_INSTALLED <name>` and records `/var/lib/hvpkg/<name>.installed`, which the guest `/init` test arm observes to execute the delivered binary and power off.

### 26.4 Pre-Built Daily-Driver Catalog & Offline Install (Card 40.2)

`xtask/src/catalog.rs` is a single source of truth for four curated daily-driver bundles (`htop 3.3.0-r0`, `curl 8.14.1-r3`, `nano 8.2-r0`, `tmux 3.5a-r0`), each a deterministic `PKG_FMT_TAR_GZ | PKG_FLAG_RUN_HOOK` overlay installing a self-contained `usr/local/bin/<name>` utility + post-install hook. `build-alpine-gui` stages the full `.hvpkg` bundles to `target/hvpkg-repo/` (served by `HttpResponder` `/pkg/index` + `/pkg/<name>-<ver>.hvpkg`) and the raw `.tar.gz` payloads to `target/linux-guest/` (`include_bytes!`-embedded in dom0's in-ROM catalog, since dom0 has no HTTP client). `hvpkg search` lists all four with their format; `hvpkg cache [<pkg>|--all]` writes them to the extended `persist0` cache; and `hvpkg install --offline` reads them back (extended cache first, small cache as fallback). `hvpkg-catalog-test` boots a `[WORK]` Alpine guest, delivers the cached `htop` bundle via `hvpkg_real_deliver`, and verifies `/usr/local/bin/htop` runs inside the guest.

### 26.5 End-to-End Gate, Regression & `v3.1.0` Closeout

`scripts/gate-40.3.sh` runs the entire Batch 40 lifecycle in a **single** KVM q35 `-smp 4` session — `hvpkg-pack-test` → `hvpkg-real-app-test` → `hvpkg-catalog-test` — asserting `HVOS_HVPKG_PACK_OK`, `HVOS_HVPKG_REAL_APP_OK`, `HVOS_HVPKG_CATALOG_OK`, `mem: free=` before == after, and zero `TRACE_FAULT` entries. The full regression suite (all of `gate-40.0`..`40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, plus `hv-abi`/`virtio-modern`/`xtask` unit tests and `cargo fmt --all --check`) passes with zero leaked frames and zero `TRACE_FAULT` entries, `handoff-baseline` is force-moved onto the clean closeout commit, and the annotated tag `v3.1.0` closes out Batches 0–40.

## Chapter 27: TemplateVM Copy-on-Write Overlays & Persistent `/home` AppVMs (`v3.2.0`)

Chapter 27 (Batch 41, `v3.2.0`) separates immutable OS templates from mutable per-VM user state — the Qubes OS `TemplateVM`/`AppVM` model — so many `[WORK]`/`[VAULT]`/`[DISP]` desktops share one read-only rootfs while their `/home` stays isolated by trust zone and survives root-delta resets.

### 27.1 Template & CoW Overlay ABI (`Hc::DomTemplateOp = 51`, Card 41.0)

One new hypercall, `Hc::DomTemplateOp = 51` (dom0/`CAP_DOM_MANAGE` only), anchors the template model. `TemplateOp` carries `Bind`/`Query`/`ResetCow`/`Unbind`/`Stats` over an 80-byte `TemplateInfo` (`template_id`, `mode`, CoW/`/home` LBA bounds and `cow_generations`, `name[32]`); the target's trust zone travels in `r9` as a `TrustZone` *value* (never a `PKG_ZONE_*` bit — the Batch 39 trap). `TemplateMode` is `ReadOnlyBase` (immutable rootfs), `CowPersist` (`[WORK]`/`[VAULT]`, non-zero disjoint CoW+`/home` slices) or `CowVolatile` (`[DISP]`, `tmpfs`, all LBAs zero). The kernel (`crates/kernel/src/template.rs`) enforces the policy before any state change: `CowPersist` outside WORK/VAULT → `-EPERM`; zero/overlapping/illegal slices → `-EINVAL`; a persistent slice overlapping a *different* live domain → `-EBUSY`; full 16-entry table → `-ENOMEM`; unknown target → `-ENOENT`. `ResetCow` bumps `cow_generations` (never touches `/home`); `DomDestroy` drops the binding automatically. Every call emits `TRACE_TEMPLATE = 12`. Persistent slices live at `persist0` LBAs `>= 43000`, clear of the snapshot and package-cache stores. `dom0> template-abi-test` exercises the full surface (bind → query → duplicate `-EBUSY` → `[DISP]`-persist `-EPERM` → volatile `-EINVAL` → `ResetCow` → unbind → teardown) with `HVOS_TEMPLATE_ABI_OK` and zero leaked frames.

### 27.2 Guest `overlayfs` Root + Per-Zone Persistent `/home` (Card 41.1)

Two new slice-offset writable `virtio-blk` devices (`VirtioBlkSlice`) expose the persistent CoW and `/home` `persist0` slices to an AppVM: `DISK_ATTACH_COW_SLICE = 14` (PCI `00:09.0`, `COW_GSI = 11`) and `DISK_ATTACH_HOME_SLICE = 15` (PCI `00:0A.0`, `HOME_GSI = 12`), both sub-ops of the existing `Hc::DomSetDisk = 39` multiplexor. Their `T_IN`/`T_OUT`/`T_FLUSH` route straight to `host_blk::read`/`write`/`flush` at `slice_start_lba + sector` — no guest-RAM copy, no frame log. The guest `/init` (`hvos_cow=persist|volatile`) mounts the read-only Alpine rootfs as the `overlayfs` lowerdir, the CoW slice as `upperdir`/`workdir` (or `tmpfs` for `[DISP]`), and the `/home` slice (or `tmpfs`) as `/home`, discovering the slices by `/sys/block/vd*/size` (4096 = CoW, 8192 = `/home`) so their `vd*` names may shift. `[WORK]` marks (`/home/work-secret.txt` + `/etc/cow-marker`) survive `dom_destroy` + respawn (`HVOS_COW_PERSIST_OK`); `[DISP]` writes ephemeral markers with zero `persist0` writeback (`HVOS_COW_VOLATILE_OK`). The CoW/`/home` images are pre-formatted ext4 slices spliced into the QEMU `persist0` disk (`create_persist_image`) at LBAs `43000..47096` (CoW, 4096 sectors) and `47096..55288` (`/home`, 8192 sectors) — deliberately *not* embedded in dom0, which would overflow its `.rodata` past the staging buffers. `dom0> vm-cow-overlay-test` → `HVOS_COW_OVERLAY_OK`.

### 27.3 `dom0> vm-template` Manager (Card 41.2)

`vm-template list` prints the built-in template catalog (`alpine-gui` id 1, `alpine-base` id 2) plus every bound child AppVM (`dom`, `zone`, `template`, `mode`, `cow_lba`, `home_lba`, `cow_gen`) via `DomTemplateOp` `Query`/`Stats`. `vm-template clone <template> <work|disp> [--slot N]` spawns a fresh AppVM — `work` binds `CowPersist` (slot 0: CoW `43000..47096` + `/home` `47096..55288`, with `DISK_ATTACH_COW_SLICE`/`DISK_ATTACH_HOME_SLICE` attached) and `disp` binds `CowVolatile` (`tmpfs`) — and prints the `dom_id`. The first `work` clone captures a pristine copy of the CoW slice into a reserved `persist0` backup (`HVOSCOWBK01` magic + region), so `vm-template reset-cow <dom_id>` can stream it back over the CoW slice (the guest `mount -t ext4` would fail on a zeroed slice) and bump `cow_generations` while leaving `/home` untouched. `vm-template-test` proves `/home/keep-me.txt` survives a root-delta reset while `/etc/wipe-me.txt` is wiped (`HVOS_VM_TEMPLATE_OK`).

### 27.4 End-to-End Gate, Regression & `v3.2.0` Closeout

`scripts/gate-41.3.sh` runs the entire Batch 41 lifecycle in a **single** KVM q35 `-smp 4` session — `template-abi-test` → `vm-cow-overlay-test` → `vm-template-test` — asserting `HVOS_TEMPLATE_ABI_OK`, `HVOS_COW_OVERLAY_OK` and `HVOS_VM_TEMPLATE_OK`, `mem: free=` before == after, and zero `TRACE_FAULT` entries. The full regression suite (all of `gate-41.0`..`41.3`, `gate-40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, plus `hv-abi`/`virtio-modern`/`xtask` unit tests and `cargo fmt --all --check`) passes with zero leaked frames and zero `TRACE_FAULT` entries, `handoff-baseline` is force-moved onto the clean closeout commit, and the annotated tag `v3.2.0` closes out Batches 0–41.

## Chapter 28: Detachable Compositor Sessions, Dirty-Rect Scanout & the Full XFCE4 + Firefox ESR Desktop (`v3.3.0`)

Chapter 28 (Batch 42, `v3.3.0`) turns hvOS from a bare Openbox + `xterm` terminal environment into a responsive daily-driver workstation without giving up `dom0` isolation or breaking any `v3.2.0` gate: the compositor can detach from a running desktop and re-attach without destroying its domains, partial-screen updates take a bounded dirty-rectangle blit path instead of copying the whole `1280×800` framebuffer, and a full XFCE4 + Firefox ESR desktop template with live host audio is available alongside the fast Openbox fallback.

### 28.1 Detachable Compositor Sessions (Card 42.0)

A desktop session is no longer bound to one uninterrupted compositor loop. `crates/dom0-rt/src/shell.rs` keeps a static `DesktopSession` holding the live `TabSession` plus the `[GUI]`/`[VAULT]`/`[DISP]` domain IDs and slice bindings. `crates/virtio-modern/src/input.rs` distinguishes `KeyAction::ShutdownDesktop` (`Ctrl+Shift+E`), with `HidBridge` recording `detach_req` (`Ctrl+Shift+Q`) separately from `shutdown_req` (`Ctrl+Shift+E` / `Ctrl+Alt+Q`).

- **`Ctrl+Shift+Q` detach:** returns to `dom0>` with the compositor loop suspended but the `[GUI]`, `[VAULT]` and `[DISP]` domains still running and their frames still allocated (`desktop: detached to dom0> (gui=d2 vault=d3; run 'vm-attach' to resume or 'vm-session-stop' / Ctrl+Shift+E to shut down)`). Operators can inspect live domains with `vm-template list` or `hvpkg list` while detached.
- **`dom0> vm-attach [--ticks N]`:** resumes the compositor and immediately re-applies the tab layout; `--ticks N` runs `N` slices and detaches again for scripted tests, and a missing session prints `vm-attach: no detached desktop session`.
- **`Ctrl+Shift+E` / `Ctrl+Alt+Q` / `dom0> vm-session-stop`:** flushes dirty NVMe sectors, destroys the tabs, releases the persist slots and returns every frame.
- **Grouped help:** `hvsh` gains `HelpGroup` + a defaulted `Backend::help_groups()`; bare `dom0> help` now prints four operator sections (`Desktop & Tabs`, `Templates & Snapshots`, `Packages & Security`, `System & Diagnostics`) and ends with `run 'help --tests' for automated verification suites`, while `help --tests` / `help all` lists every verification command.

`dom0> desktop-detach-test` + `scripts/gate-42.0.sh` drive spawn → detach (`domain_alive` + `vm-template list`) → `vm-attach --ticks 10` → `vm-session-stop` → `vm-attach` reports no session, asserting `HVOS_DESKTOP_DETACH_OK`, `mem: free=` before == after, and zero `TRACE_FAULT` entries.

### 28.2 Dirty-Rect `virtio-gpu` Scanout Fast Path (Card 42.1)

Card 42.1 adds two `Hc::DomSetFocus = 34` ops in `crates/hv-abi/src/lib.rs`:

- **`FOCUS_BLIT_RECT = 17`:** `rdi` points at a 28-byte `FocusBlitRect { dom_id, src_x, src_y, dst_x, dst_y, width, height }`; the kernel copies that rectangle 1:1 from the guest scanout into the host framebuffer, clipping against both rectangles and returning the pixel count (`-EINVAL` for zero-size or wholly out-of-scanout, `-ENOENT` for an unknown domain / no framebuffer). `dom0` stages it at `DIRTY_RECT_GPA = 0x0181_5900`.
- **`FOCUS_TAKE_DIRTY_RECT = 18`:** `rdi = dom_id`, `rdx` = `dom0` GPA for a 24-byte `DirtyBounds { x, y, w, h, seq }`; returns and clears the pending bounding box (`seq` counts damage events). `dom0` stages it at `DIRTY_BOUNDS_GPA = 0x0181_5A00`.
- **`PerfStats`** grows from 48 to 72 bytes with `dirty_x/dirty_y/dirty_w/dirty_h/dirty_seq`.

`Gpu2d` keeps two damage boxes: the eager `RESOURCE_FLUSH` box (card 34.1) and a sticky `pending` box. Because the Linux virtio-gpu driver always flushes the whole resource, `pending` is computed as the exact pixel diff of the 1:1 native-viewport blit (first/last differing column per changed row), falling back to the flush rectangle for scaled or diff-less flushes. `mark_full_dirty` (tab switch via `FOCUS_SET`, viewport change, attach) marks both so full-repaint events still degrade to `FOCUS_BLIT_SURFACE`. The tabbed compositor tick (`tick_dirty_rects`) blits a bounded pending box with `FOCUS_BLIT_RECT` when it covers less than 75% of the viewport and falls back to `FOCUS_BLIT_SURFACE` on larger updates, in Split mode, or while a boot splash is displayed.

The guest fixture `hvos_gpu_dirty_rect=1` runs `hvos-openbox-fb --dirty-rect` (stdout redirected to `/tmp/dirty.log` so console echo does not union over the box): paints a full frame, settles 400 ms, then emits one isolated `64x48` fill at `(120, 96)` with a matching DRM clip. `dom0> gpu-dirty-rect-test` consumes damage every slice like the compositor, asserts `pending damage 64x48+120+96` against `PerfStats.dirty_*`, paints a 256×48 boot splash and proves `FOCUS_BLIT_RECT` restores the whole-framebuffer checksum to baseline with rows below untouched, verifies bottom-right clipping (`200` px of a 64×48 request), rejects zero-size (`-EINVAL`) and unknown-domain requests, and asserts `HVOS_GPU_DIRTY_RECT_OK` with `mem: free=` before == after and zero `TRACE_FAULT` entries.

### 28.3 Full XFCE4 + Firefox ESR Desktop Template & Live Host Audio (Card 42.2)

`cargo xtask build-alpine-xfce` builds `target/alpine-xfce/xfce-rootfs.ext4` (1024 MiB — the installed tree including the 196 MiB `/usr/lib/firefox-esr` is ~900 MiB) from the cached Alpine 3.21 minirootfs plus 337 packages: `xfce4`, `xfce4-session`, `xfce4-panel`, `xfwm4`, `xfdesktop`, `thunar`, `xfce4-terminal`, `dbus`/`dbus-x11`, `eudev`, `gcompat`, `adw-gtk3` dark theme, `font-dejavu`, `alsa-utils`, and `firefox-esr`. `xfwm4` compositing is disabled in the skel xml to keep the dirty-rect fast path effective, and `~/Desktop` launchers start Terminal, Thunar, and Firefox ESR.

The guest `hvos_gui=xfce` arm in `TERM_INIT` probes `/dev/vd*` for a volume carrying `/usr/bin/xfce4-session` (the `hvos_gui=openbox` arm keeps probing `/usr/bin/openbox`, so an `alpine-xfce` image can never shadow `gui-rootfs.ext4`), bind-merges the template's `/usr` and `/etc` over the Alpine guest root, rebuilds the skipped `apk --no-scripts` caches (`gschemas`, gdk-pixbuf loaders) into tmpfs, generates a dbus machine-id, and starts `dbus-daemon --system` + `dbus-launch --exit-with-session startxfce4` on Xorg `:0`, verifying `xfce4-session`, `xfce4-panel`, `xfwm4`, and `/usr/bin/firefox-esr` before printing `HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1`.

On the host, `HVOS_GUI_TEMPLATE=xfce` makes every xtask runner attach `xfce-rootfs.ext4` in the read-only `gui0` slot (`xtask/src/qemu.rs`), leaving `gui-rootfs.ext4` selection untouched when unset. Interactive runs probe host audio backends `pa` → `pipewire` → `sdl` → `alsa` (validated against `qemu-system-x86_64 -audiodev help`, overridable with `HVOS_AUDIO_BACKEND`), while headless scripted gates keep `-audiodev none,id=snd0`. `dom0` gains template catalog entry `alpine-xfce` (`id = 3`), `vm-xfce-desktop [--ticks N]` (reusing the detachable `DesktopSession`, 512 MiB / 2 vCPUs / `SND_ATTACH` / `xfce-rootfs.ext4`), and `xfce-desktop-test`. `scripts/gate-42.2.sh` passes with `HVOS_XFCE_DESKTOP_OK gui=d2 ram=512MiB vcpus=2 mode=1264x752 px=950528 xfce=1 panel=1 firefox=1 free=368829`, `mem: free=` before == after, and zero `TRACE_FAULT` entries.

### 28.4 End-to-End Gate, Regression & `v3.3.0` Closeout (Card 42.3)

`scripts/gate-42.3.sh` runs the entire Batch 42 lifecycle in a **single** KVM q35 `-smp 4 -m 1536M` session with `HVOS_GUI_TEMPLATE=xfce` and a 280 MiB NVMe disk — `desktop-detach-test` → `gpu-dirty-rect-test` → `xfce-desktop-test` — asserting `HVOS_DESKTOP_DETACH_OK`, `HVOS_GPU_DIRTY_RECT_OK`, `HVOS_REAL_XFCE_SESSION_OK` and `HVOS_XFCE_DESKTOP_OK`, `mem: free=368812` before == after, and zero `TRACE_FAULT` (`kind=7`) entries. The full regression suite (all of `gate-42.0`..`42.3`, `gate-41.3`, `gate-40.3`, `gate-39.3`, `gate-38.4`, `gate-35.3`, `gate-33.4`, plus `hv-abi` 32/32 + `virtio-modern` 116/116 + `hvsh` 20/20 + `xtask` 39/39 unit tests and `cargo fmt --all --check`) passes with zero leaked frames and zero `TRACE_FAULT` entries, `handoff-baseline` is force-moved onto the clean closeout commit, and the annotated tag `v3.3.0` closes out Batches 0–42.

## Chapter 29: Calibrated TSC Fast Path, Network Compartments & the Fail-Closed Kill-Switch (`v3.4.0`)

Chapter 29 (Batch 43, `v3.4.0`) removes the two remaining sources of jitter and network trust from the workstation: guest timekeeping and compositor pacing stop thrashing CPU 0, and every AppVM's egress now passes through default-deny, unprivileged `sys-firewall` and `sys-vpn` compartments before it can touch `sys-net`.

### 29.1 Calibrated Guest TSC Clocksource & `DomSmpRun` Compositor Pacing (Card 43.0)

The host calibrates the TSC against the HPET for 100 ms at boot (`HVOS_TSC_CAL_OK khz=… source=hpet`). CPUID leaf 0 presents `GenuineIntel`, leaf `0x8000_0007` EDX bit 8 advertises an invariant TSC, leaf `0x15` supplies a 1 GHz crystal plus the calibrated EAX/EBX ratio, and leaf `0x16` reports the base MHz; Linux 6.12 guests receive `tsc=reliable clocksource=tsc` on the kernel command line and switch to `tsc` (`HVOS_GUEST_CLOCKSOURCE_OK current=tsc`, no `acpi_pm` fallback). The PM-timer byte lanes are derived from `RDTSC` and vLAPIC deadlines scale by `APIC_BUS_KHZ / tsc_khz`, so timers stay zero-drift.

The compositor no longer serializes the focused `[GUI]` onto CPU 0. `desktop_session_run`/`run_desktop_live` submit focused-tab slices through `Hc::DomSmpRun` on spare APs (two quanta per tick), throttle unfocused tabs to every eighth tick, poll with TSC-bounded delays instead of `SchedYield` spin, pace ticks at a 4 ms floor, and skip zero-pixel `FOCUS_BLIT_SURFACE` blits. `hv-trace` gains per-kind counters (`[trace] kinds: k1=…`). After `hv-trace clear` + `vm-attach --ticks 200` + `hv-trace stats`, CPU 0 records ~20k exits instead of the ~1.08M HLT-storm exits in ~5 idle seconds (~86× reduction). The companion input fix raises `INPUT_GSI` through the IOAPIC redirection entry, wakes `hlt_wait_for_timer` on vLAPIC IRR/UART RX, and adds a dedicated relative `virtio-input` pointer at `00:0B.0` (`/dev/input/event1`), so keyboard and pointer events still reach focused guests without disturbing the TSC fast path.

### 29.2 `sys-firewall` Default-Deny Egress Compartment (Card 43.1)

A new unprivileged flat relay domain (`crates/dom0-rt/src/sys_firewall.rs`, `CAP_ALL` without `CAP_NET_DRV`, grant page at `0x0200_1000`) sits between AppVM ports and `sys-net`. `NetFabric::pump_sysnet` checks each egress frame against the pure `no_std` `FwPolicy` in `crates/virtio-modern/src/firewall.rs` (45 shipped rules: WORK/GUI/DEV/DISP allow external DNS `53` and TCP `80/443` plus gateway DNS/DHCP `10.0.2.2/31` ports `53/67/68`, explicitly deny RFC1918 `10/8`/`172.16/12`/`192.168/16`, and VAULT is deny-all; custom rules override builtins newest-first and unmatched packets default-deny). Allowed frames are reflected/relayed through the `sys-firewall` domain to `sys-net`; denied frames are dropped and logged via `Hc::DomSetCaps(CAPS_AUDIT_LOG = 4)` as `op_code = 0x4301` with packed `(dst_ip << 32) | (zone << 24) | (proto << 16) | port`. `sec-audit` decodes those rows as `fw-deny dom=… zone=… dst=a.b.c.d proto=… port=…`. Operators get `dom0> fw-rule list|add|del|reset`, `sys-firewall-restart`, and `sys-firewall-test`; `vm-session-stop` and `TabSession::close_all` tear the compartment down with zero leaked frames.

### 29.3 `sys-vpn` WireGuard ProxyVM & Fail-Closed Kill-Switch (Card 43.2)

A second unprivileged compartment (`crates/dom0-rt/src/sys_vpn.rs`, `VPN_GPA = 0x0200_2000`) precedes `sys-firewall`, so VPN-routed zones (`WORK`/`DISP`/`GUI`/`DEV`) traverse `AppVM -> sys-vpn -> sys-firewall -> sys-net`; `[VAULT]` remains air-gapped. The tunnel layer in `crates/virtio-modern/src/vpn.rs` is pure `no_std`/no-`alloc` RFC 8439 ChaCha20 + Poly1305 (5×26-bit limbs) + ChaCha20-Poly1305 AEAD with WireGuard-style data framing (`type = 4` u32le + 64-bit counter + 16-byte tag, `TUNNEL_HEADER_LEN = 12`, `TUNNEL_INNER_MAX = 1544`, deterministic test key), pinned to the RFC §2.4.2/§2.5.2/§2.8.2 vectors plus encap/decap/tamper-reject tests. When `vpn` is `None` (tunnel down), `vpn_filter_egress` fails closed: the frame is dropped before the `sys-firewall` boundary, zero cleartext reaches `sys-firewall`/`sys-net`, and every attempted leak is audited as `op_code = 0x4302` (`vpn-deny dom=… zone=… dst=… proto=… port=…`). `dom0> vpn-status`, `vpn-up`, `vpn-down`, `sys-vpn-restart`, and `sys-vpn-test` drive the lifecycle; `TabSession` tears the compartment down with `close_all`, and `xtask` carries a `UdpTunnelTerminator` (deliberately not wired to a SLIRP `hostfwd` rule because that would bind the host endpoint). The same batch lands the deferred XFCE4 fixes: `/dev/shm` tmpfs + `MOZ_DISABLE_CONTENT_SANDBOX=1`/`MOZ_DISABLE_RDD_SANDBOX=1` for Firefox ESR, and the live `doom-tab` (`hvos_gui=doom hvos_gui_live=1` + read-only GUI disk) path.

### 29.4 End-to-End Gate, Regression & `v3.4.0` Closeout (Card 43.3)

`scripts/gate-43.3.sh` runs the entire Batch 43 stack in a **single** KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=xfce`, `HVOS_SLIRP_EXT=1`): `xfce-desktop-test` (XFCE4 + Firefox ESR, `HVOS_GUEST_CLOCKSOURCE_OK current=tsc`), `vm-xfce-desktop --ticks 1500` detach + `vm-attach --ticks 200` + `hv-trace stats` (CPU 0 idle delta ~20k ≤ 60k limit) + `vm-session-stop`; `fw-rule list/add/del` and `sys-firewall-test` (WORK HTTP/DNS allowed, DISP TCP/22 + RFC1918 `10.0.2.100` denied and audited as `fw-deny`, `[VAULT]` air-gapped); `vpn-status` and `sys-vpn-test` (`vpn-up` tunneled HTTP/DNS, `vpn-down` fail-closed kill-switch with `vpn-deny` audit entries and only the two kill-switch-free WORK fetches succeeding, `vpn-up` restore) plus the `vpn-up`/`sys-vpn-restart`/`vpn-down` CLI teardown. It asserts all markers, `mem: free=` before == after, and zero `TRACE_FAULT` (`kind=7`) entries. The full milestone regression (`gate-43.0`..`43.3`, `gate-42.3`, `gate-41.3`, `gate-40.3`, `gate-38.4`, `hv-abi`/`virtio-modern`/`hvsh`/`xtask` unit tests, and `cargo fmt --all --check`) passes with zero leaked frames and zero `TRACE_FAULT` entries; `handoff-baseline` is force-moved onto the clean closeout commit and the annotated tag `v3.4.0` closes out Batches 0–43.

## Chapter 30: Multi-Distro Templates, USB Isolation & At-Rest Encryption (`v3.5.0`)

Chapter 30 (Batch 44, `v3.5.0`) extends the workstation beyond Alpine: a Debian 13 (`trixie`) `glibc` template joins the template catalog, raw USB devices are brokered by an unprivileged `sys-usb` compartment with a trust-zone attachment policy, and the `persist0` `/home` and CoW slices can be sealed at rest with ChaCha20-Poly1305 — with an orderly `poweroff` that soft-offs the machine through ACPI `S5`.

### 30.1 `debian-13` (`trixie`) `glibc` Template (Card 44.0)

`cargo xtask build-debian-trixie` (`xtask/src/debian_trixie.rs`) resolves the Debian 13 `trixie` `amd64` `Packages.gz` closure for `bash`, `ca-certificates`, `curl`, `iproute2`, `wireguard-tools`, `libc6` (2.41), `util-linux`, `mount` and their dependencies, downloads the `.deb`s into `target/debian-trixie/cache/`, extracts them with `dpkg-deb -x`, and builds a 384 MiB `target/debian-trixie/trixie-rootfs.ext4` with `mke2fs -d` under `fakeroot` (all inodes `0:0`). The image carries `/sbin/init`, `/etc/hvos-debian-release`, the dynamic glibc probe `/usr/local/bin/hvos-glibc-probe` (interpreter `/lib64/ld-linux-x86-64.so.2`, `NEEDED libc.so.6`), static `/usr/local/bin/hvOS-poweroff`, and the CA bundle. An FNV-1a content stamp auto-invalidates the cache (`--force` rebuilds).

`HVOS_GUI_TEMPLATE=debian` attaches `trixie-rootfs.ext4` as the read-only `gui0` drive (`xtask/src/qemu.rs`); the Alpine `REAL_INIT` cow arm parses `hvos_tpl=debian` and scans `/dev/vd*` for `/etc/hvos-debian-release` to use as the `overlayfs` `lowerdir` with the same `persist0` CoW upperdir and `/home` slice. `dom0` registers `debian-13` (`id = 4`) in `TEMPLATE_CATALOG`, prints `debian-13(id=4,glibc)` in `vm-template list`, gains `vm-template info <name>` and `vm-app-create <name> <template>`, and adds `vm-debian-template-test` (clone `[WORK]` `debian-13` → tsc clocksource + `HVOS_DEBIAN_GLIBC_OK` + `/home/debian-keep.txt` + `/etc/debian-wipe.txt` → `vm-template reset-cow` → respawn: `keep=present wipe=gone`, `HVOS_DEBIAN_TEMPLATE_OK`). The same batch landed the deferred live-desktop fixes: `alpine-xfce` `/root` `0:0` ownership (`xfce-rootfs.ext4` rebuilt under `fakeroot`) and real `fbdoom` / `freedoom1.wad` staged into the XFCE image for `Ctrl+Shift+D`.

### 30.2 `sys-usb` Isolated USB Passthrough Compartment (Card 44.1)

A new hypercall `Hc::DomUsbOp = 52` (`UsbOp`: `UsbRegister`/`UsbAttach`/`UsbQuery`/`UsbList`/`UsbDetach`/`UsbStats`/`UsbReset`) backs a heap-free hypervisor USB registry (`crates/kernel/src/usb.rs`). Only `UsbRegister` is permitted for an unprivileged domain; the broker ops remain dom0-only, and attachment is gated by a trust-zone policy (`[VAULT]`/`[WORK]` allowed, `[DISP]` denied unless `usb-policy allow disp` sets the override bit, `[DEV]` denied). Each attach/detach/deny emits a `sec-audit` record (`USB_AUDIT_ATTACH = 0x4401`, `USB_AUDIT_DETACH = 0x4402`, `USB_AUDIT_DENY = 0x4403`, `missing_cap = bus<<24 | dev<<16 | zone<<8 | kind`) decoded as `usb-attach`/`usb-detach`/`usb-deny`.

The unprivileged `sys-usb` compartment (`crates/dom0-rt/src/sys_usb.rs`, `CAP_ALL` without `CAP_NET_DRV`, grant page at `USB_GPA = 0x0200_3000`) registers the QEMU xHCI virtual test devices (`096e:0853` FIDO2/U2F security key, `46f4:0001` USB mass-storage, `0627:0003` QEMU USB keyboard) with raw descriptor blobs. `dom0>` gains `usb-ls`, `usb-attach <dom|zone> <bus:dev>`, `usb-detach <bus:dev>`, `usb-policy`, `sys-usb-restart`, and `sys-usb-test`; attach pushes the device descriptor into the target AppVM's vsock inbox (`XFER_PUSH` → `hvos-filexfer recv` → `/tmp/hvos-usb-attached`) and the Alpine init arm `hvos_usb_attach=<bus:dev>` prints `HVOS_GUEST_USB_EXPOSED`. `scripts/gate-44.1.sh` verifies the fixtures, the audited `[DISP]` deny, `[VAULT]`/`[WORK]` attach + guest exposure, clean detach and restart with `mem: free=` before == after and zero `TRACE_FAULT`.

### 30.3 At-Rest Storage Encryption & ACPI `S5` Poweroff (Card 44.2)

A pure, heap-free `crates/virtio-modern/src/crypt_blk.rs` module (reusing the verified RFC 8439 ChaCha20-Poly1305 primitive from `vpn.rs`) seals each 512-byte `persist0` slice sector: a deterministic 12-byte nonce from salt, slice id, generation and sector index with AAD = slice id ‖ generation ‖ sector index, a 16-byte Poly1305 tag in a 512-sector tag sidecar at the `persist0` tail, and a 512-byte `HVOSCRYPTV01` volume header (salt, slice id, Poly1305 MAC under the passphrase-derived key) in a 2-sector header sidecar. The kernel enforces the policy at the `VirtioBlkSlice` boundary (`Hc::DomSetDisk` crypt ops `CRYPT_POLICY`/`CRYPT_UNLOCK`/`CRYPT_LOCK`/`CRYPT_STATUS`/`CRYPT_ENABLE_SLICE`/`CRYPT_TAMPER_SECTOR`/`CRYPT_FORMAT_SLICE`/`CRYPT_VERIFY_SECTOR`): locked by default, reads/writes fail closed (`VIRTIO_BLK_S_IOERR`) and audit `crypt-locked`; unlocked reads authenticate-decrypt (tag mismatch → zeroed sector + `crypt-tamper`) and writes seal.

`dom0>` gains `crypt-status`, `crypt-unlock <passphrase>` (header MAC verified, wrong passphrase fails closed), `crypt-lock` (zeroizes the volume key), `crypt-test` (locked-by-default fail-closed phase at the guest → unlock → guest write `/home/crypt-secret.txt` → raw `persist0` scan with zero plaintext marker leak → tampered ciphertext rejected by the Poly1305 check → respawn confirms `/home` persisted → lock zeroizes → `HVOS_CRYPT_OK`) and `poweroff` (orderly teardown of the detached session, `sys-usb`, `sys-vpn`, `sys-firewall`, `sys-net` and leftover domains, `CRYPT_LOCK`, then `Hc::Shutdown`). The kernel's `acpi_s5_poweroff` (`crates/arch-x86_64/src/cpu.rs`) writes `SLP_TYPa | SLP_EN` to the ACPI `PM1a_CNT` ports (`0x604`/`0xB004`/`0x4004`) with an ISA debug-exit (`0xF4`) fallback so QEMU exits 0; bare-metal UEFI GOP handoff is hardened by `gpu2d::sanitize_host_fb` (pitch/dimension validation, clamp to mapped bytes).

### 30.4 End-to-End Gate, Regression & `v3.5.0` Closeout (Card 44.3)

`scripts/gate-44.3.sh` runs every Batch 44 capability in a **single** KVM q35 `-smp 4 -m 1536M` session with `HVOS_GUI_TEMPLATE=debian` and `HVOS_SLIRP_EXT=1`: `vm-template list` reports `debian-13(id=4,glibc)`, `vm-template info debian-13` reports `family=debian libc=glibc`, and `vm-debian-template-test` boots a `debian-13` AppVM with `current_clocksource == tsc` and `HVOS_DEBIAN_GLIBC_OK version=2.41` (`HVOS_DEBIAN_TEMPLATE_OK`); `usb-ls` enumerates the QEMU xHCI fixtures and `sys-usb-test` proves the audited `[DISP]` deny (`usb-deny`), `[VAULT]`/`[WORK]` attach + in-guest exposure (`HVOS_GUEST_USB_EXPOSED`), clean `usb-detach` and restart (`HVOS_USB_OK`); `crypt-status` starts `locked` (slices=0, key=zeroized), `crypt-test` runs the locked-by-default fail-closed phase (`HVOS_CRYPT_LOCKED_OK`, `crypt-locked`), unlocks ChaCha20-Poly1305 `/home` with zero plaintext sector leakage, rejects tampered ciphertext, persists `/home` across restart and zeroizes the key (`HVOS_CRYPT_OK`), followed by the CLI `crypt-unlock`/`crypt-lock` lifecycle and `sec-audit` decoding; finally `dom0> poweroff` tears down everything and soft-offs QEMU via ACPI `S5` (exit 0). It asserts all markers, `mem: free=368563` before == after, and zero `TRACE_FAULT` (`kind=7`) entries.

The full milestone regression (`gate-44.3`, `gate-44.2`, `gate-44.1`, `gate-44.0`, `gate-43.3`, `gate-42.3`, `gate-41.3`, `gate-40.3`, `gate-38.4`, `cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask`, and `cargo fmt --all --check`) passes with zero leaked frames and zero `TRACE_FAULT` entries; `handoff-baseline` is force-moved onto the clean closeout commit and the annotated tag `v3.5.0` closes out Batches 0–44.

## Chapter 31: Live Desktop Networking, Audio, Top-Bar Controls & Real WireGuard Egress (`v3.6.0`)

Chapter 31 (Batch 45, `v3.6.0`) turns the isolated Qubes-style workstation into a live, interactive daily-driver environment: desktop AppVMs synchronize wall-clock time from the host CMOS RTC and route live HTTP/HTTPS/DNS through `sys-firewall -> sys-net -> SLIRP`, `virtio-snd` routes ALSA audio cleanly across XFCE4 and `fbDOOM` tabs, the `dom0` top bar exposes live compartment status badges and clickable/hotkey controls, and `sys-vpn` encapsulates real ChaCha20-Poly1305 WireGuard UDP peer datagrams over `sys-net` while `debian-13` persists `apt`/`dpkg` state on encrypted `persist0`.

### 31.1 Live Internet Egress & CMOS RTC Wall-Clock Sync (Card 45.0)

A pure CMOS RTC decoder in `crates/hv-abi/src/rtc.rs` (`decode_cmos_epoch` handling BCD/binary and 12h/24h modes, `MIN_EPOCH = 1767225600`, `days_from_civil`, 5 unit tests) lets `dom0-rt`'s `read_cmos_epoch` inject `hvos_rtc=<epoch> hvos_epoch=<epoch>` onto every Linux guest command line. Guest `/init` (`TERM_INIT` and `DEBIAN_INIT`) synchronizes the guest clock with `date -u -s @<epoch>` (`HVOS_RTC_OK`) so TLS certificates validate cleanly in Firefox ESR, `curl`, and `apt`.

When `hvos_live_net=1 hvos_net_ip=<octet>` is set, guest `/init` auto-configures `eth0` (`10.0.2.<octet>/24`), default gateway `10.0.2.2`, and `/etc/resolv.conf` (`nameserver 10.0.2.3`, `HVOS_LIVE_NET_OK`), rebinding `/tmp/resolv.conf.hvos` over the read-only `alpine-xfce` `/etc` (`HVOS_LIVE_NET_DESK_OK`). `TabSession` owns the live `NetVmSession` + `DhcpClient` lease and pumps `AppVM -> sys-firewall -> sys-net -> SLIRP` via `NetFabric::pump_sysnet`. `scripts/gate-45.0.sh` (`vm-live-net-test` + `vm-xfce-desktop --ticks 1500`) verifies `[1: GUI]` and `[2: WORK]` reach `203.0.113.10:80` through `sys-firewall -> sys-net`, blocked port 22 and RFC1918 `10.0.2.100` probes fail closed with `fw-deny` in `sec-audit`, `[VAULT]` remains air-gapped (`HVOS_LIVETEST_VAULT_AIRGAP_OK`), and `vm-xfce-desktop` auto-wires live internet with `mem: free=` before == after and zero `TRACE_FAULT`.

### 31.2 `virtio-snd` Desktop Audio Routing & Shared-Vector IRQ Fix (Card 45.1)

`crates/virtio-modern/src/audio.rs` introduces a pure `AudioMixer` (5 unit tests) backed by `crates/hv-abi/src/lib.rs` (`AUDIO_MIX_OP = 16`, `AudioMixerStats`). In the kernel (`host_audio.rs`, `hypercall.rs`, `virtio_snd.rs`), focus-gated mixing routes the focused tab's `virtio-snd` PCM stream to the host AC97 DMA ring while discarding background-tab PCM (`muted_bg_bytes` grows without blocking compositor frames) and honoring global mute/unmute.

Two kernel fixes in `crates/kernel/src/sched.rs` keep concurrent `virtio-snd` + `virtio-gpu` + `virtio-input` interrupts glitch-free: `prepare_virq` tracks `other_gsi_on_vec` so clearing one shared-vector IRQ does not mask another device on the same vector, and `record_fault` records only fatal NPF faults (`TRACE_FAULT` `kind=7`) instead of normal page-demand transitions. `alpine-xfce` exposes `/dev/snd/pcmC0D0p` and `/etc/asound.conf` (`default -> hw:0,0`). `scripts/gate-45.1.sh` (`vm-audio-tabs-test`) verifies `[1: GUI]` XFCE4 playing a 440 Hz tone with `aplay` (`HVOS_DESKTOP_AUDIO_GUEST_OK`), `[2: VAULT]` streaming continuous PCM (`HVOS_VIRTIO_SND_STREAM_LOOP_OK`), and `[3: DISP*]` running `fbDOOM` ALSA output (`HVOS_DOOM_ALSA_ROUTE_OK`), with `Ctrl+1..3` tab switches and `AUDIO_MIX_OP` mute/unmute (`HVOS_AUDIO_TABS_OK`), `mem: free=` before == after, and zero `TRACE_FAULT`.

### 31.3 Interactive `dom0` Top-Bar Status Badges & Controls (Card 45.2)

`crates/hv-abi/src/lib.rs` packs live compartment flags (`TAB_HUD_COMP_VALID`..`TAB_HUD_CRYPT_OPEN`) into unused bits `25..=30` of `TabBarReq.hud_telemetry` (`pack_tab_hud_comp`/`unpack_tab_hud_comp`) alongside `VPN_AUDIT_UP = 0x4520` and `VPN_AUDIT_DOWN = 0x4521`. A zero-`alloc` module `crates/virtio-modern/src/topbar.rs` (`CompBadges`, `TopBarHit`, `format_comp_badges`, `compute_topbar_hitboxes`, `hit_test_topbar`) is shared identically by kernel `gpu2d::render_status_bar_tabs` and `dom0-rt`'s `HidBridge::on_mouse`.

`crates/virtio-modern/src/input.rs` adds `VpnToggle` (`Ctrl+Shift+P` / `Ctrl+Shift+N`), `DebTabNew` (`Ctrl+Shift+B`), `UsbToggle` (`Ctrl+Shift+U`), and `AudioMuteToggle` (`Ctrl+Shift+M`). `dom0-rt` renders live `NET`/`FW`/`VPN`/`USB`/`CRYPT`/`SND` badges (`draw_tab_bar_hud_comp`), dispatches both hotkeys and clickable top-bar hitboxes through `drain_tab_actions`, and opens volatile CoW `debian-13` tabs via `debian_tab_open`. `scripts/gate-45.2.sh` (`vm-topbar-test`) verifies initial badge rendering (`HVOS_TOPBAR_STATE_OK`), `VPN` toggle (`vpn-up`/`vpn-down`), `SND` mute toggle, `USB` attach/deny (`usb-deny` on `[DISP*]`, `usb-attach`/`usb-detach` on `[WORK]`), and spawning a live `debian-13` tab (`HVOS_DEBIAN_GLIBC_OK`, `HVOS_TOPBAR_CTRL_OK`), with `mem: free=` before == after and zero `TRACE_FAULT`.

### 31.4 Real WireGuard UDP Peer Egress & `debian-13` Persistent `apt` Workflow (Card 45.3)

`crates/virtio-modern/src/vpn.rs` adds `#![no_std]` zero-`alloc` `VpnPeerEndpoint`, 64-packet `ReplayWindow`, `VpnTunnelState`, `wrap_wg_udp_frame`/`unwrap_wg_udp_frame`, `build_inner_udp_reply`, and `parse_wg_bootfile_port` (10 unit tests). On the host (`xtask/src/qemu.rs`), `UdpTunnelTerminator` advertises its ephemeral loopback port via SLIRP `bootfile=wg:<port>` (parsed by `DhcpClient` into `DhcpLease.wg_peer_port`), verifies ChaCha20-Poly1305 AEAD tags and anti-replay, and returns authenticated inner UDP replies (`HVOS_WG_PEER_OK`).

`NetFabric::pump_sysnet` encapsulates and decapsulates real WireGuard UDP datagrams across `sys-vpn -> sys-firewall -> sys-net -> SLIRP` while enforcing a strict fail-closed kill-switch (`vpn-deny`, zero leaked frames) when `vpn-down`. `xtask/src/debian_trixie.rs` stages dynamically-linked glibc `/usr/local/bin/hvos-wg-probe` and `hvos_wg_phase=down_write|up_check` in `DEBIAN_INIT`. `scripts/gate-45.3.sh` (`vm-wg-debian-test`) proves fail-closed kill-switch (`HVOS_WG_KILLSWITCH_GUEST_OK leaked=0`), writes `/home/debian-wg-user.txt` + `/var/cache/apt/archives` + `dpkg` status on unlocked `persist0` (`HVOS_DEBIAN_WRITE_OK`), verifies `crypt-lock` zeroizes with zero raw plaintext leak, unlocks, enables `vpn-up`, restarts `debian-13` (`HVOS_DEBIAN_PERSIST_OK home=ok dpkg=installed apt_cache=ok glibc=ok`), and round-trips authenticated WireGuard UDP peer datagrams (`HVOS_WG_DEBIAN_OK`), with `mem: free=` before == after and zero `TRACE_FAULT`.

### 31.5 End-to-End Integration, Regression & `v3.6.0` Closeout (Card 45.4)

To exercise both the `alpine-xfce` desktop and `debian-13` glibc AppVMs in a single KVM `q35` session, `xtask/src/qemu.rs` attaches `trixie-rootfs.ext4` as an optional second read-only `virtio-blk` drive (`deb0`) when `HVOS_GUI_TEMPLATE=xfce` and `HVOS_ATTACH_DEBIAN=1` are set; `host_blk.rs`, `VirtioBlkRo`, `hypercall.rs` (`DISK_ATTACH_GUI_RO` with `arg=1`), and `dom0-rt/src/shell.rs` route `debian-13` AppVMs to `deb0` while keeping `[GUI]` and `[DISP]` on `gui0`.

`scripts/gate-45.4.sh` runs all four Batch 45 suites in a single KVM `q35` `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=xfce HVOS_ATTACH_DEBIAN=1 HVOS_SLIRP_EXT=1`): `vm-live-net-test` (`HVOS_LIVENET_OK`, `HVOS_LIVETEST_RTC_OK`, `fw-deny`), `vm-audio-tabs-test` (`HVOS_REAL_XFCE_SESSION_OK`, `HVOS_DESKTOP_AUDIO_GUEST_OK`, `HVOS_DOOM_ALSA_ROUTE_OK`, `HVOS_AUDIO_TABS_OK`), `vm-topbar-test` (`HVOS_TOPBAR_STATE_OK`, `HVOS_DEBIAN_GLIBC_OK`, `HVOS_TOPBAR_CTRL_OK`, `vpn-up`/`vpn-down`, `usb-deny`/`usb-attach`/`usb-detach`), `vm-wg-debian-test` (`HVOS_WG_KILLSWITCH_GUEST_OK`, `HVOS_DEBIAN_PERSIST_OK`, `HVOS_WG_PEER_OK`, `HVOS_WG_DEBIAN_OK`, `vpn-deny`), `hv-trace dump` (`HVOS_TRACE_OK`), and `poweroff` (`-> ACPI S5`, `bye`), asserting `mem: free=368399` before == after and zero `TRACE_FAULT` (`kind=7`) entries.

The full milestone regression (`gate-45.4`, `gate-45.3`, `gate-45.2`, `gate-45.1`, `gate-45.0`, `gate-44.3`, `gate-43.3`, `gate-42.3`, `gate-41.3`, `gate-40.3`, `gate-38.4`, `cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask` 39+6+155+20+57, and `cargo fmt --all --check`) passes cleanly; `handoff-baseline` is force-moved onto the clean closeout commit and the annotated tag `v3.6.0` closes out Batches 0–45.

---

## Chapter 32: Daily-Driver Finish & Performance Tuning (Batch 46)

Batch 46 targeted interactive smoothness, real browser usability, and host-launcher ergonomics across three focused passes:

1. **Bounded `sysnet_budget` tail & SLIRP `10.0.2.3` ARP/DNS (`7ba5be9`):** Bounded the idle follow-up poll window in `NetFabric::pump_sysnet` with an immediate window + strided tail (`SYSNET_IMMEDIATE_TICKS` / `SYSNET_TAIL_STRIDE`) so guest APIC calibration and compositor ticks are not starved by idle `sys-net` slices, and added unit tests covering SLIRP `10.0.2.3` ARP/DNS forwarding in `crates/virtio-modern/src/net_gw.rs`.
2. **Scheduler `HLT` yield, `Gpu2d::coalesce_flush`, `SNAT_FLOWS = 128`, and `0x0191_0000` staging GPA (`bfa138d`):**
   - `sched.rs` yields promptly on guest `HLT` once the vLAPIC deadline is waited so idle vCPUs return slices instead of burning host time.
   - `Gpu2d::coalesce_flush` unions burst `CMD_RESOURCE_FLUSH` commands within a single virtqueue notify into `g2d.dirty` so at most one synchronous host-FB blit executes per notify while the compositor drains the union on its tick.
   - `SNAT_FLOWS` in `crates/virtio-modern/src/net_gw.rs` increased to `128` to support concurrent browser connections, and `dom0-rt`'s staging buffers moved from `0x0180_0000` to `0x0191_0000` to keep clear of embedded guest payloads.
3. **Firefox ESR tmpfs profile/NSS/fonts, `HVOS_AUDIO` fallback & `crypt-format` (`37802f9`):**
   - `xtask/src/alpine_gui.rs` and `xtask/src/iso.rs` stage a writable tmpfs profile, NSS database, and pre-warmed fontconfig cache for Firefox ESR inside the read-only `xfce-rootfs.ext4` image so live browsing starts cleanly without read-only profile errors.
   - `hvos-run` gained `HVOS_AUDIO` (`auto` -> PulseAudio -> SDL -> `none`/`dummy` fallback) so interactive launches work smoothly on WSLg, native Linux, and headless hosts.
   - `dom0>` gained `crypt-format <passphrase>` (`crates/dom0-rt/src/shell.rs`, `docs/USAGE.md`) to initialize encrypted ChaCha20-Poly1305 `persist0` slices directly from the operator shell.

---

## Chapter 33: Practical Multicore v1 (Batch 47, `v3.7.0`)

Batch 47 eliminates cross-device lock contention, cross-core vCPU migration, and synchronous compositor network stalls without introducing the complexity of dynamic work-stealing runqueues or cross-core TLB shootdowns.

### 33.1 Per-Device Lock Split & Interrupt-Safe Host-FB Blits (Card 47.1)

- **Lock split (`crates/kernel/src/{domain,sched,msr}.rs`):** Replaced the single per-domain `DOM_DEV_LOCKS` (`lock_dev`) with a domain interrupt-routing lock (`DOM_LOCKS` / `lock_dom`: `IrqSpinLock` guarding vLAPIC, IOAPIC, PIC, PIT, UART, PCI config, IPIs, vCPU state, and `raise_gsi`) plus six independent per-device plain `spin::Mutex` locks (`DevLock::{Gpu, Net, Blk, Input, Snd, Console}`). Virtio exits (`handle_modern_mmio`, legacy `EXIT_IOIO`, `snd_tick`) acquire only their device's lock, drop it, and then acquire `lock_dom` only when raising a GSI. A `virtio-blk` or `virtio-net` vCPU exit never blocks behind a `virtio-gpu` flush.
- **Runtime lock-order enforcement:** A per-CPU `DEV_HELD[cpu_id]` marker enforces the strict non-nested order `TABLE -> domain -> device -> fb CURSOR` at runtime, panicking with `[lock]` if a CPU ever acquires a second device lock or acquires `lock_dom` while holding a device lock.
- **Interrupt-safe host-FB blits (`crates/kernel/src/{virtio,fb}.rs`, `crates/virtio-modern/src/gpu2d.rs`):** `VirtioGpu::process_ctrl` opens an RAII `HostIrqWindow` (`sti` on entry when `IF=0`, `cli` on drop including early returns) solely around `CMD_RESOURCE_FLUSH` blits (`gpu2d::ctrl_uses_host_fb`), keeping LAPIC timer interrupts unmasked across full-viewport pixel copies while preserving `Gpu2d::coalesce_flush` for burst redraws and skipping host-FB locking for non-flush 2D control commands. All `fb.rs` accessors (`with_host_fb`, `with_host_fb_raw`, `set_cursor`) now serialize under `CURSOR` *before* constructing `fb.as_slice_mut()`, preventing concurrent-CPU framebuffer races and aliasing UB.

### 33.2 Static Core Pinning — Asymmetric Partitioning (Card 47.2)

- **Pure host-tested policy (`crates/hv-abi/src/affinity.rs`):** `CoreRole` (`Dom0`, `Service`, `Guest`) classifies `dom0` (`id == 1`), service compartments (`sys-net`, `sys-firewall`, `sys-vpn`, `sys-usb`), and regular guests. `CorePartition::for_cpus(n)` assigns:
  - `n >= 4` (`mode=asymmetric`): **Core 0** = `dom0` (compositor, `HidBridge`, top-bar), **Core 1** = service domains, **Cores 2..n** = guest vCPUs.
  - `n < 4` (`mode=fallback`): deterministic 1-, 2-, and 3-core partitions (`1`: `0/0/0..=0`; `2`: `0/1/1..=1`; `3`: `0/1/2..=2`).
  - Multi-vCPU guests receive strictly monotonic contiguous core spans (`cpu(vcpu 0) < cpu(vcpu 1) < ...`) when `guest_count >= nr_vcpus`, forming a strict DAG (`0 -> i -> j`) that makes AB-BA deadlocks mathematically impossible; when `guest_count < nr_vcpus`, all vCPUs pin to one guest core and use single-core round-robin.
- **Per-CPU static queues & zero migration (`crates/kernel/src/{smp,domain,sched,hypercall,hv}.rs`):** Replaced the global `SMP_READY_QUEUE` / `SMP_VCPU_QUEUE` with per-CPU `CPU_READY_QUEUES[MAX_CPUS]` and `CPU_VCPU_QUEUES[MAX_CPUS]` using targeted wakeup IPIs. `DomUnpause` executes inline when `pinned_cpu == current_cpu` (so fallback topologies cannot self-deadlock) and otherwise dispatches to `pinned_cpu` with a lock-free `IN_FLIGHT_SEQ` wait. `prepare_asid` and `prepare_ap_asid` assert `cpu.cpu_id == pinned_cpu` at runtime so ASIDs remain core-local with zero migration, and boot/domain logs emit `[smp] pin layout: ...` and `[smp] pin d<id> ...`. `hvos-run` in `~/.bashrc` defaults to `-smp 4` with an optional `HVOS_SMP` override.

### 33.3 Async Service-Domain Pump & `gate-47.0.sh` (Card 47.3)

- **Decoupled compositor network pump (`crates/virtio-modern/src/net_gw.rs`, `crates/dom0-rt/src/{sys_net,sys_firewall,sys_vpn,shell}.rs`):** Added pure host-tested `AsyncSvcPumpState` (bounded `VPN_RELAY_QUEUE_CAP = 32` FIFO direction ring + `fw_pending` counter + telemetry) and non-blocking `kick_async()` / `wait_idle()` methods on `NetVmSession`, `FirewallVmSession`, and `VpnVmSession`. `desktop_session_run` now calls `TabSession::pump_net_async()` -> `NetFabric::pump_sysnet_async()`, exchanging frames over the lock-free atomic `hvchan` SPSC rings in bounded bursts and kicking Core 1 via `Hc::DomSmpRun(SMP_RUN_SUBMIT_SLICE)` (checking `SMP_RUN_POLL != Busy` first so an in-flight slice is never double-submitted). Zero `Hc::DomUnpause` calls occur inside `desktop_session_run`; `wait_idle()` quiesces Core 1 before detach, `restart()`, or `stop()` so teardown never races `GrantUnmap`/`DomDestroy`.
- **Verification gate (`scripts/gate-47.0.sh`):** Boots a single KVM `q35` `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=xfce HVOS_ATTACH_DEBIAN=1 HVOS_SLIRP_EXT=1`), asserts `[smp] pin layout: mode=asymmetric cpus=4 dom0=0 svc=1 guests=2..=3`, verifies `dom0` -> `[0]`, all four `sys-*` services -> `[1]`, 2-vCPU `[1: GUI]` -> `[2,3]`, and 1-vCPU guests -> `[2]`/`[3]`, runs `vm-xfce-desktop --ticks 1500` + `vm-attach --ticks 200` + `vm-session-stop` (`HVOS_ASYNC_NET_OK`, `HVOS_REAL_XFCE_SESSION_OK`), `vm-topbar-test` (`HVOS_DEBIAN_GLIBC_OK`, `HVOS_TOPBAR_CTRL_OK`), and `vm-live-net-test` (`HVOS_LIVENET_OK`), and verifies `mem: free=` before == after, zero `[lock]` panics, zero `[smp]` migration violations, and zero `kind=7` (`TRACE_FAULT`) entries -> `PASS: 47.0` (`v3.7.0`).


