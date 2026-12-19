//! Phase 2 (SVM) entry point: probe for SVM, enable it, and (in later cards)
//! build the VMCB and run a guest.
//!
//! This module owns the `FrameSource` adapter over the kernel's global frame
//! allocator and the HHDM offset used to map physical frames to kernel
//! virtual addresses.

use core::sync::atomic::{AtomicU64, Ordering};

use arch_x86_64::svm::{self, FrameSource};

/// The HHDM offset, set once by [`phase2`] before any frame is mapped.
static HHDM_OFFSET: AtomicU64 = AtomicU64::new(0);

/// `FrameSource` backed by the kernel's global frame allocator
/// (`crate::memory::FRAMES`) and the HHDM offset.
pub struct KernelFrames;

impl FrameSource for KernelFrames {
    fn alloc_zeroed_frame(&mut self) -> Option<u64> {
        let pa = crate::memory::FRAMES.lock().as_mut()?.alloc()?;
        zero_range(pa, 4096);
        Some(pa)
    }

    fn alloc_zeroed_contiguous(&mut self, frames: u64, align_frames: u64) -> Option<u64> {
        let pa = crate::memory::FRAMES
            .lock()
            .as_mut()?
            .alloc_contiguous(frames, align_frames)?;
        zero_range(pa, frames * 4096);
        Some(pa)
    }

    fn phys_to_virt(&self, pa: u64) -> *mut u8 {
        (HHDM_OFFSET.load(Ordering::Relaxed) + pa) as *mut u8
    }
}

/// The HHDM offset recorded by [`phase2`].
#[cfg(feature = "shell")]
pub fn hhdm() -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed)
}

/// Zero `len` bytes at physical address `pa` through the HHDM.
fn zero_range(pa: u64, len: u64) {
    let va = (HHDM_OFFSET.load(Ordering::Relaxed) + pa) as *mut u8;
    unsafe {
        // SAFETY: `va` is the HHDM-mapped address of a physical frame range we
        // just allocated from the global allocator; it is valid for `len`
        // bytes, properly aligned, and not aliased by any other reference.
        // Writing zeros is well-defined.
        core::ptr::write_bytes(va, 0, len as usize);
    }
}

/// Phase 2: probe for SVM and enable it.
///
/// Never panics when SVM is unsupported or disabled by firmware: in that case
/// it prints a skip message and returns.
pub fn phase2(hhdm: u64) {
    HHDM_OFFSET.store(hhdm, Ordering::Relaxed);

    let caps = match svm::probe() {
        Ok(c) => c,
        Err(svm::SvmError::Unsupported) | Err(svm::SvmError::DisabledByFirmware) => {
            arch_x86_64::serial_println!("[svm] unsupported, skipping Phase 2");
            return;
        }
        Err(e) => {
            arch_x86_64::serial_println!("[svm] probe error: {:?}, skipping Phase 2", e);
            return;
        }
    };
    arch_x86_64::serial_println!(
        "[svm] probe: nrips={} npt={} asids={} flush_by_asid={} vmcb_clean={} decode_assists={}",
        caps.nrips,
        caps.npt,
        caps.asids,
        caps.flush_by_asid,
        caps.vmcb_clean,
        caps.decode_assists
    );

    let mut src = KernelFrames;
    let hsave = match svm::enable(&mut src) {
        Ok(r) => r,
        Err(e) => {
            arch_x86_64::serial_println!("[svm] enable failed: {:?}, skipping Phase 2", e);
            return;
        }
    };
    crate::smp::register_bsp_svm(hsave.pa, caps.asids, caps.flush_by_asid);
    let efer = unsafe {
        // SAFETY: EFER (0xC0000080) is a valid, readable MSR on x86_64.
        arch_x86_64::cpu::rdmsr(svm::MSR_EFER)
    };
    arch_x86_64::serial_println!("[svm] enabled (efer={:#x}, hsave={:#x})", efer, hsave.pa);

    // Build the VMCB (controls + flat 64-bit guest state). No VMRUN yet.
    let mut vcpu = match svm::vmcb::SvmVcpu::new(&mut src, caps) {
        Ok(v) => v,
        Err(e) => {
            arch_x86_64::serial_println!("[svm] vcpu alloc failed: {:?}, skipping VMCB", e);
            return;
        }
    };
    // Select the guest entry point. The `selftest-svm-ud` negative test uses a
    // payload whose first instruction is `ud2` (raises `#UD`, vector 6).
    let guest_rip = if cfg!(feature = "selftest-svm-ud") {
        crate::guest::guest_entry_ud2 as *const () as u64
    } else {
        crate::guest::guest_entry as *const () as u64
    };

    unsafe {
        // SAFETY: we are at CPL 0 with SVM enabled, and the VMCB page is valid.
        vcpu.setup_controls();
        // SAFETY: as above; `vmsave` snapshots the host's segment/sysenter state
        // into the VMCB. `rip`/`rsp` point into the guest's own code/stack.
        vcpu.setup_guest_flat64(guest_rip, crate::guest::guest_stack_top() - 8);
    }

    // Read back the VMCB fields and run the VMRUN consistency precheck.
    let v = vcpu.view();
    let efer = v.u64_at(svm_defs::OFF_EFER);
    let cr0 = v.u64_at(svm_defs::OFF_CR0);
    let cr4 = v.u64_at(svm_defs::OFF_CR4);
    let cs_attrib = v.seg(svm_defs::OFF_CS).1;
    let intercept_w4 = v.u32_at(svm_defs::OFF_INTERCEPT_W4);
    let asid = v.u32_at(svm_defs::OFF_ASID);
    match svm_defs::vmrun_precheck(efer, cr0, cr4, cs_attrib, intercept_w4, asid) {
        Ok(()) => {
            use arch_x86_64::svm::exit::Action;
            arch_x86_64::serial_println!("[svm] vmcb ready");
            // `selftest-svm-badvmcb`: clear the VMRUN intercept bit so the
            // first `VMRUN` is rejected (exit code -1 / EXIT_INVALID). Done
            // after the precheck (which requires the bit set) and right before
            // the first `run()`.
            #[cfg(feature = "selftest-svm-badvmcb")]
            {
                let mut v = vcpu.view();
                let w4 = v.u32_at(svm_defs::OFF_INTERCEPT_W4);
                v.set_u32(svm_defs::OFF_INTERCEPT_W4, w4 & !svm_defs::W4_VMRUN);
            }
            // Run the guest in a loop, handling each exit.
            loop {
                unsafe {
                    // SAFETY: SVM is enabled, we are at CPL 0, and the VMCB is
                    // valid and consistent (the precheck just passed).
                    vcpu.run();
                }
                match unsafe {
                    // SAFETY: a VMRUN has just returned, so the VMCB holds a
                    // valid exit code; SVM is enabled and we are at CPL 0.
                    vcpu.handle_exit()
                } {
                    Action::Resume => continue,
                    Action::Halt => break,
                    Action::Fatal => {
                        // In the negative-test builds the guest dying is the
                        // expected outcome: report it and exit QEMU cleanly
                        // (code 0x10) instead of panicking. The default build
                        // still panics on a Fatal exit.
                        if cfg!(feature = "selftest-svm-ud")
                            || cfg!(feature = "selftest-svm-badvmcb")
                        {
                            arch_x86_64::serial_println!(
                                "[hvos] guest died (expected in selftest)"
                            );
                            arch_x86_64::cpu::qemu_exit(0x10);
                        } else {
                            panic!("guest died");
                        }
                    }
                }
            }
            arch_x86_64::serial_println!("[hvos] guest halted cleanly");

            // Teardown: disable SVM (clear EFER.SVME), verify the bit is
            // actually clear, and mark Phase 2 complete. `qemu_exit(0x10)`
            // remains the last statement of `_start` (see main.rs).
            svm::disable();
            let efer = unsafe {
                // SAFETY: EFER (0xC0000080) is a valid, readable MSR on x86_64.
                arch_x86_64::cpu::rdmsr(svm::MSR_EFER)
            };
            if ((efer >> 12) & 1) != 0 {
                panic!("[svm] EFER.SVME still set after disable (efer={:#x})", efer);
            }
            arch_x86_64::serial_println!("[svm] disabled (efer={:#x})", efer);
            arch_x86_64::serial_println!("[hvos] Phase 2 complete");
        }
        Err(e) => {
            arch_x86_64::serial_println!("[svm] vmcb precheck failed: {}", e);
            panic!("[svm] vmcb precheck failed: {}", e);
        }
    }
}

/// Phase 3: nested paging. Runs only when the CPU reports NPT (KVM); skips otherwise.
pub fn phase3(hhdm: u64) {
    let caps = match svm::probe() {
        Ok(c) if c.npt => c,
        _ => {
            arch_x86_64::serial_println!("[npt] unsupported, skipping Phase 3");
            return;
        }
    };
    let mut src = KernelFrames;
    if let Err(e) = svm::enable(&mut src) {
        arch_x86_64::serial_println!("[svm] p3 enable failed: {:?}, skipping Phase 3", e);
        return;
    }
    stage_npt(hhdm, caps);
    stage_io(hhdm, caps);
    stage_sched(hhdm, caps);
    svm::disable();
    let efer = unsafe {
        // SAFETY: EFER (0xC0000080) is a valid, readable MSR on x86_64.
        arch_x86_64::cpu::rdmsr(svm::MSR_EFER)
    };
    arch_x86_64::serial_println!("[svm] p3 disabled (efer={:#x})", efer);
    arch_x86_64::serial_println!("[hvos] Phase 3 complete");
}

/// Card 5.1 selftest: a ring-3 guest executes VMMCALL; the hypervisor must inject #GP(0).
#[cfg(feature = "selftest-cpl")]
pub fn selftest_cpl(hhdm: u64) {
    let caps = match svm::probe() {
        Ok(c) if c.npt => c,
        _ => {
            arch_x86_64::serial_println!("[npt] unsupported, skipping cpl selftest");
            return;
        }
    };
    let mut src = KernelFrames;
    if let Err(e) = svm::enable(&mut src) {
        arch_x86_64::serial_println!("[svm] cpl selftest enable failed: {:?}", e);
        return;
    }
    let dom = crate::domain::Domain::create(
        hhdm,
        caps,
        1,
        1,
        alloc::string::String::new(),
        "cpl",
        crate::payloads5::cpl3_vmmcall(),
    );
    let mut doms = alloc::vec![dom];
    crate::sched::run_selected(hhdm, &mut doms, None);
    let died = doms[0].status == crate::domain::Status::Died;
    svm::disable();
    if died {
        arch_x86_64::serial_println!("[hvos] cpl selftest ok");
    } else {
        arch_x86_64::serial_println!("[hvos] cpl selftest FAILED (guest was not stopped)");
    }
}

/// Image sink that writes into dom0's guest memory.
#[cfg(feature = "dom0")]
struct Dom0Sink<'a> {
    hhdm: u64,
    ex: &'a gmem::Extents,
}

#[cfg(feature = "dom0")]
impl elf64::ImageSink for Dom0Sink<'_> {
    fn write(&mut self, gpa: u64, data: &[u8]) -> Result<(), ()> {
        gmem::copy_to_guest(
            self.ex,
            &mut crate::mem3::HhdmMem { hhdm: self.hhdm },
            gpa,
            data,
        )
        .map_err(|_| ())
    }

    fn zero(&mut self, gpa: u64, len: usize) -> Result<(), ()> {
        gmem::zero_guest(
            self.ex,
            &mut crate::mem3::HhdmMem { hhdm: self.hhdm },
            gpa,
            len as u64,
        )
        .map_err(|_| ())
    }
}

/// Card 5.4: boot `dom0` (Domain 1, privileged, 32 MiB) from the Limine module `dom0.elf`
/// and run it until it issues `Hc::Shutdown`.
#[cfg(feature = "dom0")]
pub fn boot_dom0(hhdm: u64) {
    let module = crate::boot::MODULES
        .response()
        .and_then(|r| r.modules().iter().find(|f| f.path().ends_with("dom0.elf")));
    let Some(module) = module else {
        arch_x86_64::serial_println!("[hvos] dom0 module missing");
        crate::fb::early_log_warn(format_args!("[hvos] dom0 module missing"));
        return;
    };
    let image = module.data();
    arch_x86_64::serial_println!("[hvos] dom0 module found ({} bytes)", image.len());
    crate::fb::early_log_args(format_args!("[hvos] dom0 starting ({} bytes)", image.len()));
    let caps = match svm::probe() {
        Ok(c) if c.npt && c.nrips => c,
        _ => {
            arch_x86_64::serial_println!("[npt] unsupported, skipping dom0");
            crate::fb::early_log_warn(format_args!("[npt] unsupported, skipping dom0"));
            return;
        }
    };
    let mut src = KernelFrames;
    if let Err(e) = svm::enable(&mut src) {
        arch_x86_64::serial_println!("[svm] dom0 enable failed: {:?}", e);
        crate::fb::early_log_warn(format_args!("[svm] dom0 enable failed: {:?}", e));
        return;
    }
    let Some(mut dom) = crate::domain::Domain::try_create_empty(
        hhdm,
        caps,
        1,
        alloc::string::String::from("dom0"),
        8192,
    ) else {
        arch_x86_64::serial_println!("[hvos] dom0 out of memory");
        crate::fb::early_log_warn(format_args!("[hvos] dom0 out of memory"));
        svm::disable();
        return;
    };
    dom.privileged = true;
    dom.log_pin();
    let entry = elf64::load_elf64(
        image,
        &mut Dom0Sink {
            hhdm,
            ex: &dom.extents,
        },
    );
    match entry {
        Ok(entry) if dom.extents.contains(entry, 1) => {
            dom.vcpu.view().set_u64(svm_defs::OFF_RIP, entry);
            dom.built = true;
            dom.state = hv_abi::DomState::Running;
            crate::sched::run_to_end(hhdm, &mut dom, None);
        }
        _ => {
            arch_x86_64::serial_println!("[hvos] dom0 image load failed");
            crate::fb::early_log_warn(format_args!("[hvos] dom0 image load failed"));
        }
    }
    // Tear down anything dom0 left behind, then dom0 itself.
    let left: alloc::vec::Vec<_> = crate::domain::TABLE.lock().doms.drain(..).collect();
    for d in left {
        d.destroy();
    }
    dom.destroy();
    svm::disable();
    arch_x86_64::serial_println!("[hvos] dom0 shutdown");
}

/// Card 5.2 selftest: a privileged test domain drives the domain-control hypercalls.
#[cfg(feature = "selftest-domhc")]
pub fn selftest_domhc(hhdm: u64) {
    let caps = match svm::probe() {
        Ok(c) if c.npt => c,
        _ => {
            arch_x86_64::serial_println!("[npt] unsupported, skipping domhc selftest");
            return;
        }
    };
    let mut src = KernelFrames;
    if let Err(e) = svm::enable(&mut src) {
        arch_x86_64::serial_println!("[svm] domhc selftest enable failed: {:?}", e);
        return;
    }
    let free = || {
        crate::memory::FRAMES
            .lock()
            .as_ref()
            .map_or(0, |a| a.free_frames())
    };
    let before = free();
    let mut dom = crate::domain::Domain::create(
        hhdm,
        caps,
        1,
        1,
        alloc::string::String::from("dom0-test"),
        "domhc",
        crate::payloads5::domhc_parent(),
    );
    dom.privileged = true;
    crate::sched::run_to_end(hhdm, &mut dom, None);
    // Anything the test domain left behind is torn down here so the pool check is exact.
    let left: alloc::vec::Vec<_> = crate::domain::TABLE.lock().doms.drain(..).collect();
    let leftover = left.len();
    for d in left {
        d.destroy();
    }
    dom.destroy();
    let balanced = free() == before;
    svm::disable();
    let halted = crate::hypercall::shutdown_requested();
    if halted && leftover == 0 && balanced {
        arch_x86_64::serial_println!("[hvos] domhc selftest ok");
    } else {
        arch_x86_64::serial_println!(
            "[hvos] domhc selftest FAILED (halt={} leftover={} balanced={})",
            halted,
            leftover,
            balanced
        );
    }
}

/// Build a one-RAM (1 MiB, GPA 0) own-address-space NPT guest running `payload` at GPA 0x1000.
pub(crate) fn build_guest(
    hhdm: u64,
    caps: svm::SvmCaps,
    payload: &[u8],
    asid: u32,
) -> (
    svm::vmcb::SvmVcpu,
    u64,
    gmem::Extents,
    npt::Npt,
    alloc::vec::Vec<crate::mem3::Alloc>,
) {
    try_build_guest(hhdm, caps, payload, asid, 256, npt::PageSize::Size2M)
        .expect("npt stage: guest build")
}

/// Like [`build_guest`] with `pages` RAM pages (at least 256: the guest layout needs 1 MiB)
/// and an explicit NPT leaf size. Returns `None` (after freeing everything it allocated)
/// when host frames run out.
pub(crate) fn try_build_guest(
    hhdm: u64,
    caps: svm::SvmCaps,
    payload: &[u8],
    asid: u32,
    pages: u64,
    leaf: npt::PageSize,
) -> Option<(
    svm::vmcb::SvmVcpu,
    u64,
    gmem::Extents,
    npt::Npt,
    alloc::vec::Vec<crate::mem3::Alloc>,
)> {
    let mut src = crate::mem3::Recorder::new();
    let r = build_guest_in(hhdm, caps, payload, asid, pages.max(256), leaf, &mut src);
    if r.is_none() {
        crate::mem3::free_all(&src.log);
    }
    r.map(|(v, h, e, n)| (v, h, e, n, src.log))
}

fn build_guest_in(
    hhdm: u64,
    caps: svm::SvmCaps,
    payload: &[u8],
    asid: u32,
    pages: u64,
    leaf: npt::PageSize,
    src: &mut crate::mem3::Recorder,
) -> Option<(svm::vmcb::SvmVcpu, u64, gmem::Extents, npt::Npt)> {
    use crate::mem3::{GuestTables, HhdmMem, RecTables};
    use npt::{Npt, PageSize, Perm};

    let ram: u64 = pages * 4096;
    let ram_hpa = src.alloc_zeroed_contiguous(pages, 1)?;
    let mut ex = gmem::Extents::new();
    ex.add(gmem::Extent {
        gpa: 0,
        hpa: ram_hpa,
        len: ram,
    })
    .ok()?;

    let mut npt = Npt::new(&mut RecTables { hhdm, rec: src })?;
    npt.map_range(
        &mut RecTables { hhdm, rec: src },
        0,
        ram_hpa,
        ram,
        Perm::RWX,
        leaf,
    )
    .ok()?;
    arch_x86_64::serial_println!("[npt] guest ram mapped ({} KiB)", ram / 1024);

    let mut gt = GuestTables::new(hhdm, ram_hpa);
    let mut gpt = Npt::new(&mut gt)?;
    gpt.map_range(&mut gt, 0, 0, 1 << 30, Perm::RWX, PageSize::Size2M)
        .ok()?;
    assert_eq!(
        gpt.root(),
        0x2000,
        "npt stage: guest root must be GPA 0x2000"
    );

    gmem::copy_to_guest(&ex, &mut HhdmMem { hhdm }, 0x1000, payload).ok()?;

    let mut vcpu = svm::vmcb::SvmVcpu::new(src, caps).ok()?;
    unsafe {
        // SAFETY: SVM is enabled, we are at CPL 0, and the VMCB page is valid.
        vcpu.setup_controls_npt(npt.root(), asid);
        vcpu.setup_guest_own_aspace(0x1000, 0xF0000, 0x2000, 0);
    }
    // Card 6.0: physical interrupts (LAPIC timer) exit with EXIT_INTR instead of
    // being delivered to the guest, so the scheduler can preempt it.
    {
        let mut v = vcpu.view();
        let w3 = v.u32_at(svm_defs::OFF_INTERCEPT_W3);
        v.set_u32(svm_defs::OFF_INTERCEPT_W3, w3 | svm_defs::W3_INTR);
        let ic = v.u32_at(svm_defs::OFF_INT_CTL);
        v.set_u32(svm_defs::OFF_INT_CTL, ic | svm_defs::INT_CTL_V_INTR_MASKING);
    }
    Some((vcpu, ram_hpa, ex, npt))
}

/// A guest with its own address space under NPT, ending in a nested page fault.
fn stage_npt(hhdm: u64, caps: svm::SvmCaps) {
    let (mut vcpu, ..) = build_guest(hhdm, caps, crate::payloads::npf(), 1);
    loop {
        vcpu.view().set_u32(svm_defs::OFF_TLB_CTL, 1);
        unsafe {
            // SAFETY: SVM enabled, VMCB consistent, CPL 0.
            vcpu.run();
        }
        let (code, info1, info2) = vcpu.exit_info();
        match code {
            svm_defs::EXIT_NPF => {
                let n = svm_defs::NpfInfo::decode(info1, info2);
                arch_x86_64::serial_println!(
                    "[npf] gpa={:#x} present={} write={} fetch={}",
                    n.gpa,
                    n.present,
                    n.write,
                    n.fetch
                );
                break;
            }
            _ => {
                arch_x86_64::serial_println!("[p3] unexpected exit {:#x}", code);
                panic!("npt stage: exit code {:#x}", code);
            }
        }
    }
    arch_x86_64::serial_println!("[hvos] npt stage ok");
}

/// IOIO / MSR / hypercall intercepts exercised on hardware.
fn stage_io(hhdm: u64, caps: svm::SvmCaps) {
    if !caps.nrips {
        arch_x86_64::serial_println!("[p3] needs nrips");
        panic!("io stage: nrips required");
    }
    let (mut vcpu, ..) = build_guest(hhdm, caps, crate::payloads::io(), 1);
    loop {
        vcpu.view().set_u32(svm_defs::OFF_TLB_CTL, 1);
        unsafe {
            // SAFETY: SVM enabled, VMCB consistent, CPL 0.
            vcpu.run();
        }
        let (code, info1, info2) = vcpu.exit_info();
        match code {
            svm_defs::EXIT_IOIO => {
                let io = svm_defs::IoioInfo::decode(info1, info2);
                if io.string || io.rep {
                    arch_x86_64::serial_println!("[p3] unexpected exit string io");
                    panic!("io stage: string io");
                }
                let mask: u64 = match io.size {
                    1 => 0xFF,
                    2 => 0xFFFF,
                    _ => 0xFFFF_FFFF,
                };
                let rax = vcpu.rax();
                if io.is_in {
                    arch_x86_64::serial_println!(
                        "[io] in port={:#x} size={} -> {:#x}",
                        io.port,
                        io.size,
                        mask
                    );
                    let new = if io.size == 4 {
                        mask
                    } else {
                        (rax & !mask) | mask
                    };
                    vcpu.set_rax(new);
                } else {
                    arch_x86_64::serial_println!(
                        "[io] out port={:#x} size={} val={:#x}",
                        io.port,
                        io.size,
                        rax & mask
                    );
                }
                vcpu.view().set_u64(svm_defs::OFF_RIP, io.next_rip);
            }
            svm_defs::EXIT_MSR => {
                let msr = vcpu.regs.rcx as u32;
                if info1 == 0 {
                    let val: u64 = if msr == 0x1B { 0xFEE0_0900 } else { 0 };
                    arch_x86_64::serial_println!("[msr] read {:#x} -> {:#x}", msr, val);
                    vcpu.set_rax(val & 0xFFFF_FFFF);
                    vcpu.regs.rdx = val >> 32;
                } else {
                    let val = (vcpu.regs.rdx << 32) | (vcpu.rax() & 0xFFFF_FFFF);
                    arch_x86_64::serial_println!("[msr] write {:#x} = {:#x}", msr, val);
                }
                // SAFETY: NPT is enabled and nrips was checked, so nRIP is used (no byte decoding).
                if !unsafe { vcpu.advance_rip() } {
                    arch_x86_64::serial_println!("[p3] needs nrips");
                    panic!("io stage: no nrip");
                }
            }
            svm_defs::EXIT_VMMCALL if vcpu.rax() == 0x7f00 => {
                arch_x86_64::serial_println!("[hc] report {:#x}", vcpu.regs.rdi);
                vcpu.set_rax(0);
                // SAFETY: NPT is enabled and nrips was checked, so nRIP is used (no byte decoding).
                if !unsafe { vcpu.advance_rip() } {
                    panic!("io stage: no nrip");
                }
            }
            svm_defs::EXIT_HLT => break,
            _ => {
                arch_x86_64::serial_println!("[p3] unexpected exit {:#x}", code);
                panic!("io stage: exit code {:#x}", code);
            }
        }
    }
    arch_x86_64::serial_println!("[hvos] io stage ok");
}

/// Two domains running the hello payload under the cooperative round-robin scheduler.
fn stage_sched(hhdm: u64, caps: svm::SvmCaps) {
    if !caps.nrips {
        arch_x86_64::serial_println!("[p3] needs nrips");
        panic!("sched stage: nrips required");
    }
    let mut doms = [
        crate::domain::Domain::new(hhdm, caps, 1, crate::payloads::hello()),
        crate::domain::Domain::new(hhdm, caps, 2, crate::payloads::hello()),
    ];
    crate::sched::run(hhdm, &mut doms);
    arch_x86_64::serial_println!("[hvos] sched stage ok");
}
