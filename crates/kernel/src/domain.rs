//! A domain: one guest with its own RAM, NPT and vCPU (layout of stage 3.3).

use alloc::string::String;
use arch_x86_64::svm::{self, vmcb::SvmVcpu};

/// Per-vCPU lifecycle state (mirrors `hv_abi::VCPU_STATE_*`, card 31.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum VcpuState {
    Offline = hv_abi::VCPU_STATE_OFFLINE,
    Runnable = hv_abi::VCPU_STATE_RUNNABLE,
    WaitSipi = hv_abi::VCPU_STATE_WAIT_SIPI,
    Halted = hv_abi::VCPU_STATE_HALTED,
    Dead = hv_abi::VCPU_STATE_DEAD,
}

/// Secondary vCPU (AP, `vcpu_id = 1..MAX_VCPUS_PER_DOM`) control block (card 31.0).
/// Each AP owns a dedicated 4 KiB VMCB frame (plus host-save/IOPM/MSRPM via [`SvmVcpu`],
/// all tracked in `Domain::allocs` so `Domain::destroy` frees every frame with zero leaks),
/// along with its own `Vlapic`, `GuestMsrs`, and FPU save area.
#[allow(dead_code)]
pub struct ApVcpu {
    pub id: u32,
    pub apic_id: u32,
    pub state: VcpuState,
    pub vcpu: SvmVcpu,
    pub vlapic: vlapic::Vlapic,
    pub vlapic_tsc: u64,
    pub msrs: crate::msr::GuestMsrs,
    pub pending_virq: Option<u8>,
    pub virq_backlog: alloc::vec::Vec<u8>,
    pub halted: bool,
    pub xcr0: u64,
    pub fpu: alloc::vec::Vec<u8>,
    pub last_cpu: u32,
    pub last_asid: u32,
    pub last_asid_gen: u32,
    pub last_apic_id: u32,
    /// Statically pinned physical host CPU for this secondary vCPU (card 47.2).
    pub pinned_cpu: u32,
    pub dispatched: core::sync::atomic::AtomicBool,
    pub host_apic_id: core::sync::atomic::AtomicU32,
    pub irq_pending: core::sync::atomic::AtomicBool,
}

pub struct Domain {
    pub id: u32,
    #[allow(dead_code)]
    pub ram_hpa: u64,
    pub extents: gmem::Extents,
    #[allow(dead_code)]
    pub npt: npt::Npt,
    pub vcpu: SvmVcpu,
    pub state: hv_abi::DomState,
    /// Shell-visible lifecycle state.
    pub status: Status,
    pub name: String,
    /// Payload name ("hello" or "npf").
    pub payload: &'static str,
    /// Every host allocation made for this domain (freed by [`Domain::destroy`]).
    pub allocs: alloc::vec::Vec<crate::mem3::Alloc>,
    /// May issue the domain-control hypercalls (`dom0`).
    pub privileged: bool,
    /// An image was loaded by `DomBuild` (the domain may be unpaused).
    pub built: bool,
    /// External interrupt vector waiting to be injected into the guest.
    pub pending_virq: Option<u8>,
    /// Vectors raised while `pending_virq` held a different one (oldest first, no duplicates).
    /// `prepare_virq` promotes them one at a time, so a device completion IRQ is not lost when
    /// the vLAPIC timer (or another device) fires before the guest can take it.
    pub virq_backlog: alloc::vec::Vec<u8>,
    /// The guest executed `hlt` with interrupts enabled and awaits a virtual interrupt.
    pub halted: bool,
    /// Virtual PCI bus (config ports 0xCF8..=0xCFF).
    pub pci: crate::pci::PciBus,
    /// Emulated virtio-console, virtio-blk and virtio-vsock (ports 0xC000..=0xC0BF).
    pub virtio: crate::virtio::VirtioDevices,
    /// Emulated 16550A on COM1 (ports 0x3F8..=0x3FF).
    pub uart: crate::uart16550::Uart16550,
    /// PIT Channel 2 + port 0x61 for guest TSC calibration.
    pub pit: crate::cpuid::PitCh2,
    /// Emulated early-boot MSRs.
    pub msrs: crate::msr::GuestMsrs,
    /// Virtual local APIC (MMIO page at `vlapic::VLAPIC_BASE_GPA`).
    pub vlapic: vlapic::Vlapic,
    /// Host TSC at the last vLAPIC timer sync (the timer counts down in TSC time).
    pub vlapic_tsc: u64,
    /// Dual 8259A PIC stub (ports 0x20..=0x21, 0xA0..=0xA1).
    pub pic: ioapic::Pic8259,
    /// Emulated IOAPIC (MMIO at `ioapic::IOAPIC_BASE_GPA`).
    pub ioapic: ioapic::Ioapic,
    /// Guest XCR0 (validated on every XSETBV exit; reset value 1 = x87 only).
    pub xcr0: u64,
    /// Extended FPU/SSE/AVX save area (XSAVE or FXSAVE image, 64-byte aligned inside).
    fpu: alloc::vec::Vec<u8>,
    /// Logical host CPU index that last executed this domain (`u32::MAX` = none yet).
    pub last_cpu: u32,
    /// Per-CPU ASID last assigned to this domain.
    pub last_asid: u32,
    /// Per-CPU ASID generation counter matching `last_asid`.
    pub last_asid_gen: u32,
    /// Host Local APIC ID of the physical core that last executed this domain.
    pub last_apic_id: u32,
    /// Static scheduling role (`dom0` / `service` / `guest`, card 47.2).
    pub core_role: hv_abi::affinity::CoreRole,
    /// Monotonic guest slot assigned at creation for deterministic static pinning (card 47.2).
    pub guest_slot: u32,
    /// Statically pinned physical host CPU for vCPU 0 (card 47.2; zero migration).
    pub pinned_cpu: u32,
    /// Per-domain capability mask (`hv_abi::CAP_*`, card 27.0).
    pub caps: u64,
    /// Total configured vCPU count (`1..=hv_abi::MAX_VCPUS_PER_DOM`, card 31.0).
    pub nr_vcpus: u32,
    /// Lifecycle state of BSP (`vcpu 0`).
    pub bsp_state: VcpuState,
    /// Secondary vCPUs (`vcpu 1..nr_vcpus-1`), initialized in `VcpuState::WaitSipi`.
    pub ap_vcpus: alloc::vec::Vec<ApVcpu>,
    /// Logical vCPU currently loaded into the primary `Domain` fields (`0` = BSP, `1..N-1` = AP).
    pub active_vcpu: u32,
    /// Signals concurrently executing AP vCPUs to exit their `VMRUN` loop cleanly.
    pub ap_stop: core::sync::atomic::AtomicBool,
    /// Number of AP vCPUs currently executing concurrently on other physical host cores.
    pub ap_running_count: core::sync::atomic::AtomicU32,
    /// Set if any concurrently executing AP vCPU hit a fatal exit.
    pub ap_fatal: core::sync::atomic::AtomicBool,
    /// Concise hypervisor exit/fault reason captured when this domain transitions to `Dying`.
    pub exit_reason: [u8; 96],
    pub exit_reason_len: usize,
}

/// Per-domain interrupt-routing & cross-vCPU lock pool (indexed by `dom_id % MAX_LIVE_DOMAINS`).
/// Covers vLAPIC/IOAPIC/PIC/PIT/UART/PCI config, IPIs, vCPU state and `raise_gsi` — but NOT
/// virtio device state, which uses the per-device [`lock_device`] locks (card 47.1).
/// Kept outside `Domain` so callers can hold the guard while mutably borrowing `&mut Domain`.
static DOM_LOCKS: [crate::smp::IrqSpinLock<()>; MAX_LIVE_DOMAINS] =
    [const { crate::smp::IrqSpinLock::new(()) }; MAX_LIVE_DOMAINS];

/// Per-device lock classes (card 47.1). Lock order is `TABLE -> domain -> device -> fb CURSOR`
/// and a CPU holds at most one device lock at a time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum DevLock {
    /// Modern `virtio-gpu` (BAR4 MMIO).
    Gpu = 0,
    /// Modern `virtio-net` (BAR4 MMIO).
    Net = 1,
    /// Legacy `virtio-blk` devices (`blk`, `blk2`, `blk3`, `blk4`).
    Blk = 2,
    /// Modern `virtio-input` keyboard + pointer.
    Input = 3,
    /// `virtio-snd` (modern MMIO, legacy PIO and the periodic `snd_tick`).
    Snd = 4,
    /// Legacy `virtio-console` + `virtio-vsock`.
    Console = 5,
}

/// Number of [`DevLock`] classes.
pub const DEV_LOCK_CLASSES: usize = 6;

/// Per-domain, per-device locks. Plain (non-IRQ-disabling) spin locks: they are only taken in
/// VMEXIT-handler context (host IF already 0) and never from IRQ context, so the GPU path may
/// briefly re-enable host interrupts while holding `DevLock::Gpu` (card 47.1).
static DEV_LOCKS: [[spin::Mutex<()>; DEV_LOCK_CLASSES]; MAX_LIVE_DOMAINS] =
    [const { [const { spin::Mutex::new(()) }; DEV_LOCK_CLASSES] }; MAX_LIVE_DOMAINS];

/// No device lock held on this CPU.
const DEV_HELD_NONE: u8 = 0xFF;

/// Per-CPU marker of the device lock class currently held (`DEV_HELD_NONE` when none); enforces
/// the non-nested `domain -> device` discipline at runtime (card 47.1).
static DEV_HELD: [core::sync::atomic::AtomicU8; arch_x86_64::acpi::MAX_CPUS] =
    [const { core::sync::atomic::AtomicU8::new(DEV_HELD_NONE) }; arch_x86_64::acpi::MAX_CPUS];

fn dev_held_slot() -> &'static core::sync::atomic::AtomicU8 {
    &DEV_HELD[(crate::smp::current_cpu().cpu_id as usize) % arch_x86_64::acpi::MAX_CPUS]
}

/// Acquire the per-domain interrupt-routing / IPI / vCPU-state lock for `dom_id`.
/// Panics if this CPU holds a device lock (the order is `domain -> device`, never the reverse).
pub fn lock_dom(dom_id: u32) -> crate::smp::IrqSpinGuard<'static, ()> {
    let held = dev_held_slot().load(core::sync::atomic::Ordering::Relaxed);
    if held != DEV_HELD_NONE {
        panic!(
            "[lock] d{} domain lock taken while holding device lock class {}",
            dom_id, held
        );
    }
    DOM_LOCKS[(dom_id as usize) % MAX_LIVE_DOMAINS].lock()
}

/// Guard for one per-device lock; clears this CPU's held marker on drop.
pub struct DevGuard {
    _g: spin::MutexGuard<'static, ()>,
    slot: &'static core::sync::atomic::AtomicU8,
}

impl Drop for DevGuard {
    fn drop(&mut self) {
        self.slot
            .store(DEV_HELD_NONE, core::sync::atomic::Ordering::Relaxed);
    }
}

/// Acquire device lock `class` of `dom_id`. Panics if this CPU already holds a device lock.
pub fn lock_device(dom_id: u32, class: DevLock) -> DevGuard {
    let slot = dev_held_slot();
    let held = slot.load(core::sync::atomic::Ordering::Relaxed);
    if held != DEV_HELD_NONE {
        panic!(
            "[lock] d{} device lock class {} taken while holding device lock class {}",
            dom_id, class as u8, held
        );
    }
    let g = DEV_LOCKS[(dom_id as usize) % MAX_LIVE_DOMAINS][class as usize].lock();
    slot.store(class as u8, core::sync::atomic::Ordering::Relaxed);
    DevGuard { _g: g, slot }
}

impl Domain {
    /// The domain lock, only for multi-vCPU domains (single-vCPU guests keep the lock-free path).
    pub fn dom_guard(&self) -> Option<crate::smp::IrqSpinGuard<'static, ()>> {
        (self.nr_vcpus > 1).then(|| lock_dom(self.id))
    }

    /// Device lock `class`, only for multi-vCPU domains.
    pub fn dev_guard(&self, class: DevLock) -> Option<DevGuard> {
        (self.nr_vcpus > 1).then(|| lock_device(self.id, class))
    }
}

// SAFETY: a `Domain` is exclusively owned by one CPU at a time (either in `TABLE`, in
// `smp::SMP_READY_QUEUE`, or actively executing on a single core), so its internal raw
// VMCB/NPT pointers are never aliased across cores.
unsafe impl Send for Domain {}

/// Fresh save area: init-state image (FCW 0x37F, MXCSR 0x1F80, XSTATE_BV 0) plus alignment slack.
fn new_fpu_area() -> alloc::vec::Vec<u8> {
    let mut v = alloc::vec![0u8; crate::cpuid::xsave_area_size().max(512) + 64];
    let off = fpu_off(&v);
    v[off..off + 2].copy_from_slice(&0x37Fu16.to_le_bytes());
    v[off + 24..off + 28].copy_from_slice(&0x1F80u32.to_le_bytes());
    v
}

/// The VMCB starts from the host's CR4 (now with OSXSAVE); guests must enable it themselves.
fn clear_osxsave(vcpu: &arch_x86_64::svm::vmcb::SvmVcpu) {
    let mut v = vcpu.view();
    let cr4 = v.u64_at(svm_defs::OFF_CR4);
    v.set_u64(svm_defs::OFF_CR4, cr4 & !crate::cpuid::CR4_OSXSAVE);
}

/// Offset of the first 64-byte aligned byte of `v`.
fn fpu_off(v: &[u8]) -> usize {
    v.as_ptr().align_offset(64)
}

/// Maximum number of live domains (including a running privileged caller).
pub const MAX_LIVE_DOMAINS: usize = 8;

/// Hypervisor-wide table of hypercall-managed domains. Ids start at 2 (1 is `dom0`)
/// and are never reused within a boot. The domain that issues a hypercall is taken
/// out of the table while it runs, so it is never in the table itself.
pub struct DomTable {
    pub doms: alloc::vec::Vec<Domain>,
    pub next_id: u32,
}

// SAFETY: `DomTable` is guarded by `IrqSpinLock` and each `Domain` is exclusively owned
// by one CPU at a time.
unsafe impl Send for DomTable {}

pub static TABLE: crate::smp::IrqSpinLock<DomTable> = crate::smp::IrqSpinLock::new(DomTable {
    doms: alloc::vec::Vec::new(),
    next_id: 2,
});

/// Shell-visible domain state.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ready,
    Halted,
    Died,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ready => "ready",
            Status::Halted => "halted",
            Status::Died => "died",
        }
    }
}

impl Domain {
    /// Queue external interrupt `vec` for injection without discarding an undelivered one.
    pub fn raise_virq(&mut self, vec: u8) {
        // Record IRQ injection for flight recorder (card 36.0).
        crate::trace::record_irq_inject(
            self.id as u16,
            self.active_vcpu as u8,
            vec,
            self.active_vcpu as u8,
        );
        const MAX_BACKLOG: usize = 8;
        match self.pending_virq {
            None => self.pending_virq = Some(vec),
            Some(v) if v == vec => {}
            Some(_) => {
                if !self.virq_backlog.contains(&vec) && self.virq_backlog.len() < MAX_BACKLOG {
                    self.virq_backlog.push(vec);
                }
            }
        }
    }

    /// Return the `LDR` register of `vcpu_id`, accounting for `self.active_vcpu` swaps.
    fn vcpu_ldr(&self, vcpu_id: u32) -> u32 {
        if vcpu_id == self.active_vcpu {
            self.vlapic.ldr
        } else if vcpu_id == 0 {
            self.ap_vcpus[(self.active_vcpu - 1) as usize].vlapic.ldr
        } else {
            self.ap_vcpus[(vcpu_id - 1) as usize].vlapic.ldr
        }
    }

    /// Latch `vec` into `target`'s vLAPIC IRR and wake it, accounting for `self.active_vcpu`.
    fn set_vcpu_irr(&mut self, target: u32, vec: u8) {
        // Record IRQ injection for flight recorder (card 36.0) when targeting a different vCPU.
        if target != self.active_vcpu {
            crate::trace::record_irq_inject(self.id as u16, target as u8, vec, target as u8);
        }
        if target == self.active_vcpu {
            self.vlapic.set_irr(vec);
            self.halted = false;
        } else if target == 0 {
            let parked = &mut self.ap_vcpus[(self.active_vcpu - 1) as usize];
            parked.vlapic.set_irr(vec);
            parked.halted = false;
        } else {
            let ap = &mut self.ap_vcpus[(target - 1) as usize];
            ap.vlapic.set_irr(vec);
            ap.halted = false;
            ap.irq_pending
                .store(true, core::sync::atomic::Ordering::Release);
        }
    }

    /// Route IOAPIC `gsi` to the target vCPU programmed in its redirection table entry
    /// (supporting both physical and flat-logical destination modes, card 31.2).
    pub fn raise_gsi(&mut self, hhdm: u64, gsi: u8) {
        let Some((vec, dest, dest_logical)) = self.ioapic.route_gsi_target(gsi) else {
            return;
        };
        if self.nr_vcpus <= 1 {
            self.raise_virq(vec);
            return;
        }
        let target = if dest_logical {
            let mut chosen = 0u32;
            for v in 0..self.nr_vcpus {
                let bits = (self.vcpu_ldr(v) >> 24) as u8;
                let hit = if bits != 0 {
                    (bits & dest) != 0
                } else {
                    ((1u8 << v) & dest) != 0
                };
                if hit {
                    chosen = v;
                    break;
                }
            }
            chosen
        } else if (dest as u32) < self.nr_vcpus {
            dest as u32
        } else {
            0
        };
        self.set_vcpu_irr(target, vec);
        if target == 0 {
            if self
                .ap_running_count
                .load(core::sync::atomic::Ordering::Relaxed)
                > 0
            {
                crate::smp::kick_host_apic(hhdm, self.last_apic_id);
            }
        } else {
            let host_apic = self.ap_vcpus[(target - 1) as usize]
                .host_apic_id
                .load(core::sync::atomic::Ordering::Acquire);
            if host_apic != u32::MAX {
                crate::smp::kick_host_apic(hhdm, host_apic);
            }
        }
    }

    /// Build a domain with 1 MiB RAM at GPA 0, `payload` at 0x1000 and ASID = `id`.
    pub fn new(hhdm: u64, caps: svm::SvmCaps, id: u32, payload: &[u8]) -> Self {
        Self::create(hhdm, caps, id, id, String::new(), "", payload)
    }

    /// Like [`Domain::new`] with an explicit ASID, name and payload name.
    pub fn create(
        hhdm: u64,
        caps: svm::SvmCaps,
        id: u32,
        asid: u32,
        name: String,
        payload_name: &'static str,
        payload: &[u8],
    ) -> Self {
        let (vcpu, ram_hpa, extents, npt, allocs) =
            crate::hv::build_guest(hhdm, caps, payload, asid);
        clear_osxsave(&vcpu);
        Self {
            id,
            ram_hpa,
            extents,
            npt,
            vcpu,
            state: hv_abi::DomState::Running,
            status: Status::Ready,
            name,
            payload: payload_name,
            allocs,
            privileged: false,
            built: false,
            pending_virq: None,
            virq_backlog: alloc::vec::Vec::new(),
            halted: false,
            pci: crate::pci::PciBus::new(),
            virtio: crate::virtio::VirtioDevices::new(id),
            uart: crate::uart16550::Uart16550::new(),
            pit: crate::cpuid::PitCh2::new(),
            msrs: crate::msr::GuestMsrs::new(),
            vlapic: vlapic::Vlapic::new(0),
            vlapic_tsc: 0,
            pic: ioapic::Pic8259::new(),
            ioapic: ioapic::Ioapic::new(),
            xcr0: 1,
            fpu: new_fpu_area(),
            last_cpu: u32::MAX,
            last_asid: 0,
            last_asid_gen: 0,
            last_apic_id: 0,
            core_role: hv_abi::affinity::CoreRole::Dom0,
            guest_slot: 0,
            pinned_cpu: 0,
            caps: hv_abi::CAP_ALL,
            nr_vcpus: 1,
            bsp_state: VcpuState::Runnable,
            ap_vcpus: alloc::vec::Vec::new(),
            active_vcpu: 0,
            ap_stop: core::sync::atomic::AtomicBool::new(false),
            ap_running_count: core::sync::atomic::AtomicU32::new(0),
            ap_fatal: core::sync::atomic::AtomicBool::new(false),
            exit_reason: [0u8; 96],
            exit_reason_len: 0,
        }
    }

    /// Record the first exit/fault reason when the domain stops running.
    pub fn set_exit_reason(&mut self, args: core::fmt::Arguments<'_>) {
        if self.exit_reason_len > 0 {
            return;
        }
        struct SliceWriter<'a> {
            buf: &'a mut [u8],
            len: usize,
        }
        impl core::fmt::Write for SliceWriter<'_> {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                let rem = self.buf.len().saturating_sub(self.len);
                let n = s.len().min(rem);
                self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
                self.len += n;
                Ok(())
            }
        }
        let mut w = SliceWriter {
            buf: &mut self.exit_reason,
            len: 0,
        };
        let _ = core::fmt::write(&mut w, args);
        self.exit_reason_len = w.len;
    }

    /// Last recorded hypervisor exit/fault reason (empty while still live).
    pub fn exit_reason_str(&self) -> &str {
        core::str::from_utf8(&self.exit_reason[..self.exit_reason_len]).unwrap_or("")
    }

    /// Emit a single structured `[dom-exit]` summary line to serial when a Linux/faulted domain dies.
    pub fn log_exit_summary(&self) {
        if !self.uart.tx_seen() && self.status != Status::Died {
            return;
        }
        let reason = if self.exit_reason_len > 0 {
            self.exit_reason_str()
        } else if self.status == Status::Died {
            "fatal"
        } else {
            "halt"
        };
        let tty = self.uart.diag_summary();
        if tty.is_empty() {
            arch_x86_64::serial_println!(
                "[dom-exit] d{} ({}) reason={}",
                self.id,
                self.name,
                reason
            );
        } else {
            arch_x86_64::serial_println!(
                "[dom-exit] d{} ({}) reason={} tty={}",
                self.id,
                self.name,
                reason,
                tty
            );
        }
    }

    /// An empty, unprivileged `domU` with `pages` RAM pages (not yet built). `None` when
    /// the host frame pool cannot satisfy the request (nothing is leaked).
    pub fn try_create_empty(
        hhdm: u64,
        caps: svm::SvmCaps,
        id: u32,
        name: String,
        pages: u64,
    ) -> Option<Self> {
        let (vcpu, ram_hpa, extents, npt, allocs) =
            crate::hv::try_build_guest(hhdm, caps, &[], id, pages, npt::PageSize::Size4K)?;
        clear_osxsave(&vcpu);
        let core_role = hv_abi::affinity::classify_role(id, &name);
        let guest_slot = if core_role == hv_abi::affinity::CoreRole::Guest {
            crate::smp::next_guest_slot()
        } else {
            0
        };
        let mut pins = [0u32; hv_abi::MAX_VCPUS_PER_DOM as usize];
        crate::smp::partition().assign_vcpus(core_role, 1, guest_slot, &mut pins);
        Some(Self {
            id,
            ram_hpa,
            extents,
            npt,
            vcpu,
            state: hv_abi::DomState::Created,
            status: Status::Ready,
            name,
            payload: "domu",
            allocs,
            privileged: false,
            built: false,
            pending_virq: None,
            virq_backlog: alloc::vec::Vec::new(),
            halted: false,
            pci: crate::pci::PciBus::new(),
            virtio: crate::virtio::VirtioDevices::new(id),
            uart: crate::uart16550::Uart16550::new(),
            pit: crate::cpuid::PitCh2::new(),
            msrs: crate::msr::GuestMsrs::new(),
            vlapic: vlapic::Vlapic::new(0),
            vlapic_tsc: 0,
            pic: ioapic::Pic8259::new(),
            ioapic: ioapic::Ioapic::new(),
            xcr0: 1,
            fpu: new_fpu_area(),
            last_cpu: u32::MAX,
            last_asid: 0,
            last_asid_gen: 0,
            last_apic_id: 0,
            core_role,
            guest_slot,
            pinned_cpu: pins[0],
            caps: hv_abi::CAP_ALL,
            nr_vcpus: 1,
            bsp_state: VcpuState::Runnable,
            ap_vcpus: alloc::vec::Vec::new(),
            active_vcpu: 0,
            ap_stop: core::sync::atomic::AtomicBool::new(false),
            ap_running_count: core::sync::atomic::AtomicU32::new(0),
            ap_fatal: core::sync::atomic::AtomicBool::new(false),
            exit_reason: [0u8; 96],
            exit_reason_len: 0,
        })
    }

    /// Configure this domain for `count` (`1..=MAX_VCPUS_PER_DOM`) vCPUs, allocating a dedicated
    /// 4 KiB VMCB (and `SvmVcpu` support frames) for each secondary vCPU `1..count-1` in
    /// `VcpuState::WaitSipi`. All allocated frames are recorded in `self.allocs` (or freed
    /// immediately on OOM) so [`Domain::destroy`] leaks zero frames.
    pub fn set_vcpus(&mut self, caps: svm::SvmCaps, count: u32) -> Result<u32, hv_abi::Errno> {
        if count < 1 || count > hv_abi::MAX_VCPUS_PER_DOM || count < self.nr_vcpus {
            return Err(hv_abi::Errno::Inval);
        }
        if count == self.nr_vcpus {
            return Ok(self.nr_vcpus);
        }
        let extra = (count - self.nr_vcpus) as u64;
        let free = crate::memory::FRAMES
            .lock()
            .as_ref()
            .map_or(0, |a| a.free_frames());
        // Each SvmVcpu allocates 7 frames (1 VMCB + 1 host_save + 3 IOPM + 2 MSRPM).
        if free < extra * 8 + 8 {
            return Err(hv_abi::Errno::NoMem);
        }
        let mut rec = crate::mem3::Recorder::new();
        let mut new_aps = alloc::vec::Vec::with_capacity(extra as usize);
        for vcpu_id in self.nr_vcpus..count {
            let Ok(mut vcpu) = SvmVcpu::new(&mut rec, caps) else {
                crate::mem3::free_all(&rec.log);
                return Err(hv_abi::Errno::NoMem);
            };
            // SAFETY: SVM is enabled, we are at CPL 0, and the VMCB page + NPT root are valid.
            unsafe {
                vcpu.setup_controls_npt(self.npt.root(), self.id);
                vcpu.setup_guest_own_aspace(0, 0, 0x2000, 0);
            }
            {
                let mut v = vcpu.view();
                let w3 = v.u32_at(svm_defs::OFF_INTERCEPT_W3);
                v.set_u32(svm_defs::OFF_INTERCEPT_W3, w3 | svm_defs::W3_INTR);
                let ic = v.u32_at(svm_defs::OFF_INT_CTL);
                v.set_u32(svm_defs::OFF_INT_CTL, ic | svm_defs::INT_CTL_V_INTR_MASKING);
            }
            clear_osxsave(&vcpu);
            let mut ap_msrs = crate::msr::GuestMsrs::new();
            // APs clear the BSP flag (bit 8) in IA32_APIC_BASE (0xFEE0_0800).
            ap_msrs.apic_base = 0xFEE0_0800;
            new_aps.push(ApVcpu {
                id: vcpu_id,
                apic_id: vcpu_id,
                state: VcpuState::WaitSipi,
                vcpu,
                vlapic: vlapic::Vlapic::new(vcpu_id),
                vlapic_tsc: 0,
                msrs: ap_msrs,
                pending_virq: None,
                virq_backlog: alloc::vec::Vec::new(),
                halted: false,
                xcr0: 1,
                fpu: new_fpu_area(),
                last_cpu: u32::MAX,
                last_asid: 0,
                last_asid_gen: 0,
                last_apic_id: 0,
                pinned_cpu: 0,
                dispatched: core::sync::atomic::AtomicBool::new(false),
                host_apic_id: core::sync::atomic::AtomicU32::new(u32::MAX),
                irq_pending: core::sync::atomic::AtomicBool::new(false),
            });
        }
        self.allocs.extend_from_slice(&rec.log);
        self.ap_vcpus.extend(new_aps);
        self.nr_vcpus = count;
        // Recompute static core pins across BSP + AP vCPUs using the domain's fixed guest slot
        // so multi-vCPU guests receive strictly monotonic contiguous spans (card 47.2).
        let mut pins = [0u32; hv_abi::MAX_VCPUS_PER_DOM as usize];
        crate::smp::partition().assign_vcpus(self.core_role, count, self.guest_slot, &mut pins);
        self.pinned_cpu = pins[0];
        for (idx, ap) in self.ap_vcpus.iter_mut().enumerate() {
            ap.pinned_cpu = pins[idx + 1];
        }
        Ok(self.nr_vcpus)
    }

    /// True when every secondary vCPU is pinned to a distinct online SVM-capable AP core strictly
    /// greater than `self.pinned_cpu` (DAG-safe parallel AP execution, card 47.2).
    pub fn has_parallel_ap_pins(&self) -> bool {
        if self.ap_vcpus.is_empty() {
            return false;
        }
        let mut ap_cpus = [0u32; hv_abi::MAX_VCPUS_PER_DOM as usize];
        let n = self.ap_vcpus.len().min(ap_cpus.len());
        for (i, ap) in self.ap_vcpus.iter().take(n).enumerate() {
            if !crate::smp::cpu_can_run(ap.pinned_cpu) {
                return false;
            }
            ap_cpus[i] = ap.pinned_cpu;
        }
        crate::smp::partition().can_run_ap_parallel(self.pinned_cpu, &ap_cpus[..n])
    }

    /// Log this domain's resolved static core-pinning assignment (card 47.2).
    pub fn log_pin(&self) {
        let mut cpus = alloc::string::String::new();
        let _ = core::fmt::write(&mut cpus, format_args!("{}", self.pinned_cpu));
        for ap in &self.ap_vcpus {
            let _ = core::fmt::write(&mut cpus, format_args!(",{}", ap.pinned_cpu));
        }
        arch_x86_64::serial_println!(
            "[smp] pin d{} name={} role={} cpus=[{}]",
            self.id,
            self.name,
            self.core_role.as_str(),
            cpus
        );
    }

    /// Snapshot metadata for `vcpu_id` (`0..self.nr_vcpus`).
    pub fn vcpu_info(&self, vcpu_id: u32) -> Option<hv_abi::VcpuInfo> {
        if vcpu_id == 0 {
            Some(hv_abi::VcpuInfo {
                vcpu_id: 0,
                apic_id: 0,
                state: self.bsp_state as u32,
                nr_vcpus: self.nr_vcpus,
                vmcb_pa: self.vcpu.vmcb.pa,
                rip: self.vcpu.view().u64_at(svm_defs::OFF_RIP),
            })
        } else {
            let ap = self.ap_vcpus.get((vcpu_id - 1) as usize)?;
            Some(hv_abi::VcpuInfo {
                vcpu_id: ap.id,
                apic_id: ap.apic_id,
                state: ap.state as u32,
                nr_vcpus: self.nr_vcpus,
                vmcb_pa: ap.vcpu.vmcb.pa,
                rip: ap.vcpu.view().u64_at(svm_defs::OFF_RIP),
            })
        }
    }

    /// Swap the active vCPU fields on `self` with `self.ap_vcpus[ap_idx]`.
    /// Call once before running AP `ap_idx + 1` and once after to restore BSP (`active_vcpu == 0`).
    pub fn swap_active_vcpu(&mut self, ap_idx: usize) {
        let ap = &mut self.ap_vcpus[ap_idx];
        core::mem::swap(&mut self.vcpu, &mut ap.vcpu);
        core::mem::swap(&mut self.bsp_state, &mut ap.state);
        core::mem::swap(&mut self.vlapic, &mut ap.vlapic);
        core::mem::swap(&mut self.vlapic_tsc, &mut ap.vlapic_tsc);
        core::mem::swap(&mut self.msrs, &mut ap.msrs);
        core::mem::swap(&mut self.pending_virq, &mut ap.pending_virq);
        core::mem::swap(&mut self.virq_backlog, &mut ap.virq_backlog);
        core::mem::swap(&mut self.halted, &mut ap.halted);
        core::mem::swap(&mut self.xcr0, &mut ap.xcr0);
        core::mem::swap(&mut self.fpu, &mut ap.fpu);
        self.active_vcpu = if self.active_vcpu == 0 {
            (ap_idx as u32) + 1
        } else {
            0
        };
    }

    /// Reset an AP VMCB to x86 real-mode INIT or SIPI entry state (AMD SVM requires EFER.SVME=1).
    fn reset_ap_vmcb_real_mode(vcpu: &mut SvmVcpu, cs_sel: u16, cs_base: u64, rip: u64) {
        use svm_defs as d;
        vcpu.regs = arch_x86_64::svm::vmcb::GuestRegs::default();
        let mut v = vcpu.view();
        // 16-bit real-mode code/data segment attributes: P=1, DPL=0, S=1, accessed.
        const ATTR_REAL_CODE: u16 = 0x009B;
        const ATTR_REAL_DATA: u16 = 0x0093;
        v.set_seg(d::OFF_CS, cs_sel, ATTR_REAL_CODE, 0xFFFF, cs_base);
        v.set_seg(d::OFF_DS, 0, ATTR_REAL_DATA, 0xFFFF, 0);
        v.set_seg(d::OFF_ES, 0, ATTR_REAL_DATA, 0xFFFF, 0);
        v.set_seg(d::OFF_SS, 0, ATTR_REAL_DATA, 0xFFFF, 0);
        v.set_seg(d::OFF_FS, 0, ATTR_REAL_DATA, 0xFFFF, 0);
        v.set_seg(d::OFF_GS, 0, ATTR_REAL_DATA, 0xFFFF, 0);
        v.set_seg(d::OFF_GDTR, 0, 0, 0xFFFF, 0);
        v.set_seg(d::OFF_IDTR, 0, 0, 0xFFFF, 0);
        v.set_u64(d::OFF_CR0, 0x6000_0010);
        v.set_u64(d::OFF_CR3, 0);
        v.set_u64(d::OFF_CR4, 0);
        v.set_u64(d::OFF_EFER, 0x1000); // SVME must remain set for VMRUN
        v.set_u64(d::OFF_RFLAGS, 0x2);
        v.set_u64(d::OFF_RIP, rip);
        v.set_u64(d::OFF_RSP, 0);
        v.set_u64(d::OFF_RAX, 0);
        v.set_u64(d::OFF_EVENT_INJ, 0);
        v.set_u32(d::OFF_TLB_CTL, 1);
    }

    /// Deliver a decoded vLAPIC IPI (`INIT`, `SIPI`, or `FIXED`) from `src` to
    /// matching target vCPUs in `0..self.nr_vcpus` (cards 31.1 & 31.2).
    pub fn deliver_ipi(&mut self, req: vlapic::IpiRequest) {
        self.deliver_ipi_from(self.active_vcpu, req);
    }

    /// Like [`Domain::deliver_ipi`] with an explicit source `vcpu_id` (used by parallel APs).
    pub fn deliver_ipi_from(&mut self, src: u32, req: vlapic::IpiRequest) {
        let nr = self.nr_vcpus;
        for target in 0..nr {
            let target_ldr = self.vcpu_ldr(target);
            let matched = match req.shorthand {
                vlapic::SHORTHAND_NONE => {
                    if req.dest_logical {
                        let mask = req.dest_apic_id & 0xFF;
                        let ldr_bits = target_ldr >> 24;
                        if ldr_bits != 0 {
                            (ldr_bits & mask) != 0
                        } else {
                            ((1u32 << target) & mask) != 0
                        }
                    } else {
                        target == req.dest_apic_id
                    }
                }
                vlapic::SHORTHAND_SELF => target == src,
                vlapic::SHORTHAND_ALL_INCL_SELF => true,
                vlapic::SHORTHAND_ALL_EXCL_SELF => target != src,
                _ => false,
            };
            if !matched {
                continue;
            }
            match req.delivery_mode {
                vlapic::DELIVERY_INIT => {
                    // Ignore INIT de-assert and INIT targeting BSP or self.
                    if !req.level_assert || target == 0 || target == src {
                        continue;
                    }
                    let ap = &mut self.ap_vcpus[(target - 1) as usize];
                    Self::reset_ap_vmcb_real_mode(&mut ap.vcpu, 0xF000, 0xFFFF_0000, 0xFFF0);
                    ap.state = VcpuState::WaitSipi;
                    ap.halted = false;
                    ap.pending_virq = None;
                    ap.virq_backlog.clear();
                    ap.vlapic = vlapic::Vlapic::new(target);
                }
                vlapic::DELIVERY_STARTUP => {
                    // SIPI wakes an AP currently in `WAIT_SIPI` into real-mode `(VV<<8):0`.
                    if target == 0 || target == src {
                        continue;
                    }
                    let ap = &mut self.ap_vcpus[(target - 1) as usize];
                    if ap.state != VcpuState::WaitSipi {
                        continue;
                    }
                    let cs_sel = (req.vector as u16) << 8;
                    let cs_base = (req.vector as u64) << 12;
                    Self::reset_ap_vmcb_real_mode(&mut ap.vcpu, cs_sel, cs_base, 0);
                    ap.state = VcpuState::Runnable;
                    ap.halted = false;
                }
                vlapic::DELIVERY_FIXED => {
                    self.set_vcpu_irr(target, req.vector);
                }
                _ => {}
            }
        }
    }

    /// Restore an `ApVcpu`'s FPU/SSE/AVX save area on the executing physical CPU.
    pub fn ap_fpu_load(ap: &mut ApVcpu) {
        let host = crate::cpuid::host_xcr0();
        let off = fpu_off(&ap.fpu);
        // SAFETY: `ap.fpu` holds a valid 64-byte aligned save area of size `xsave_area_size()`.
        unsafe {
            let p = ap.fpu.as_ptr().add(off);
            if host != 0 {
                arch_x86_64::cpu::xsetbv(host);
                arch_x86_64::cpu::xrstor(p, host);
                arch_x86_64::cpu::xsetbv(ap.xcr0);
            } else {
                arch_x86_64::cpu::fxrstor(p);
            }
        }
    }

    /// Save an `ApVcpu`'s FPU/SSE/AVX state on the executing physical CPU.
    pub fn ap_fpu_save(ap: &mut ApVcpu) {
        let host = crate::cpuid::host_xcr0();
        let off = fpu_off(&ap.fpu);
        // SAFETY: as in `ap_fpu_load`.
        unsafe {
            let p = ap.fpu.as_mut_ptr().add(off);
            if host != 0 {
                arch_x86_64::cpu::xsetbv(host);
                arch_x86_64::cpu::xsave(p, host);
            } else {
                arch_x86_64::cpu::fxsave(p);
            }
        }
    }

    /// RAM size in pages.
    /// Switch the CPU to this domain's FPU/SSE/AVX state: restore the saved image with XCR0 at
    /// the host mask (so state outside the guest's XCR0 is reset too), then load the guest XCR0.
    pub fn fpu_load(&mut self) {
        let host = crate::cpuid::host_xcr0();
        let off = fpu_off(&self.fpu);
        // SAFETY: `fpu` holds a valid image (init-state or written by `fpu_save`) at a
        // 64-byte aligned offset with at least `xsave_area_size()` bytes after it; XCR0 is
        // the host mask while XRSTOR runs, and `self.xcr0` was validated against it.
        unsafe {
            let p = self.fpu.as_ptr().add(off);
            if host != 0 {
                arch_x86_64::cpu::xsetbv(host);
                arch_x86_64::cpu::xrstor(p, host);
                arch_x86_64::cpu::xsetbv(self.xcr0);
            } else {
                arch_x86_64::cpu::fxrstor(p);
            }
        }
    }

    /// Save this domain's FPU/SSE/AVX state (inverse of [`Domain::fpu_load`]).
    pub fn fpu_save(&mut self) {
        let host = crate::cpuid::host_xcr0();
        let off = fpu_off(&self.fpu);
        // SAFETY: as in `fpu_load`; the area is large enough and 64-byte aligned.
        unsafe {
            let p = self.fpu.as_mut_ptr().add(off);
            if host != 0 {
                arch_x86_64::cpu::xsetbv(host);
                arch_x86_64::cpu::xsave(p, host);
            } else {
                arch_x86_64::cpu::fxsave(p);
            }
        }
    }

    pub fn mem_pages(&self) -> u64 {
        self.extents.total_bytes() / 4096
    }

    /// Free every host frame recorded for this domain.
    pub fn destroy(self) {
        crate::mem3::free_all(&self.allocs);
    }
}
