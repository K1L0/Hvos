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
    /// Per-domain capability mask (`hv_abi::CAP_*`, card 27.0).
    pub caps: u64,
    /// Total configured vCPU count (`1..=hv_abi::MAX_VCPUS_PER_DOM`, card 31.0).
    pub nr_vcpus: u32,
    /// Lifecycle state of BSP (`vcpu 0`).
    pub bsp_state: VcpuState,
    /// Secondary vCPUs (`vcpu 1..nr_vcpus-1`), initialized in `VcpuState::WaitSipi`.
    pub ap_vcpus: alloc::vec::Vec<ApVcpu>,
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
            caps: hv_abi::CAP_ALL,
            nr_vcpus: 1,
            bsp_state: VcpuState::Runnable,
            ap_vcpus: alloc::vec::Vec::new(),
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
            caps: hv_abi::CAP_ALL,
            nr_vcpus: 1,
            bsp_state: VcpuState::Runnable,
            ap_vcpus: alloc::vec::Vec::new(),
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
            new_aps.push(ApVcpu {
                id: vcpu_id,
                apic_id: vcpu_id,
                state: VcpuState::WaitSipi,
                vcpu,
                vlapic: vlapic::Vlapic::new(vcpu_id),
                vlapic_tsc: 0,
                msrs: crate::msr::GuestMsrs::new(),
                pending_virq: None,
                virq_backlog: alloc::vec::Vec::new(),
                halted: false,
                xcr0: 1,
                fpu: new_fpu_area(),
            });
        }
        self.allocs.extend_from_slice(&rec.log);
        self.ap_vcpus.extend(new_aps);
        self.nr_vcpus = count;
        Ok(self.nr_vcpus)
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
