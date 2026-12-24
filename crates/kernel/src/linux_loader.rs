//! Linux guest loader: 16 MiB RAM, flat GDT, identity page tables, `boot_params`, VMCB entry state.

use crate::domain::Domain;
use crate::mem3::{HhdmMem, RecTables, Recorder};
use arch_x86_64::svm::FrameSource;
use hv_abi::Errno;
use linux_boot::{
    GUEST_BOOT_PARAMS_GPA, GUEST_CMDLINE_GPA, GUEST_GDT_GPA, GUEST_INITRD_GPA, GUEST_KERNEL_GPA,
    GUEST_PD_GPA, GUEST_PDPT_GPA, GUEST_PML4_GPA, GUEST_STACK_TOP, LINUX_GUEST_RAM_BYTES,
};
use npt::{PageSize, Perm};

/// Longest accepted kernel command line (the region 0x8000..0x10_0000 is free).
const MAX_CMDLINE: usize = 4096;
/// Page-table flags: present | writable (intermediate levels).
const PT_P_RW: u64 = 0x3;
/// Page-table flags: present | writable | page size (2 MiB leaf).
const PT_P_RW_PS: u64 = 0x83;
/// Most 2 MiB identity pages one 4 KiB guest page directory can hold (1 GiB).
const PD_MAX_ENTRIES: u64 = 512;
/// Second 4 KiB identity page directory (1..2 GiB), placed in the unused page right below the
/// initial stack (`0x6000..0x6FF0`).
const GUEST_PD1_GPA: u64 = GUEST_PD_GPA + 0x1000;
/// Maximum Linux guest RAM supported below the 32-bit PCI MMIO hole (`0xFE00_0000`), keeping the
/// 3-entry E820 layout intact (3 GiB = 786,432 4 KiB pages).
const MAX_LINUX_GUEST_RAM_BYTES: u64 = 3 * 1024 * 1024 * 1024;

fn err(e: Errno) -> i64 {
    e as i64
}

/// Make sure `dom` has at least [`LINUX_GUEST_RAM_BYTES`] of contiguous mapped guest RAM.
/// New frames are recorded in `dom.allocs`, so `Domain::destroy` frees all of them.
fn ensure_ram(dom: &mut Domain, hhdm: u64) -> Result<(), i64> {
    let cur = dom.extents.total_bytes();
    let want = LINUX_GUEST_RAM_BYTES as u64;
    if cur >= want {
        return Ok(());
    }
    let extra = want - cur;
    let mut rec = Recorder::new();
    let Some(hpa) = rec.alloc_zeroed_contiguous(extra / 4096, 1) else {
        return Err(err(Errno::NoMem));
    };
    let mapped = dom.npt.map_range(
        &mut RecTables {
            hhdm,
            rec: &mut rec,
        },
        cur,
        hpa,
        extra,
        Perm::RWX,
        PageSize::Size4K,
    );
    let added = dom.extents.add(gmem::Extent {
        gpa: cur,
        hpa,
        len: extra,
    });
    // Whatever happened, keep every frame tracked until destroy: a partially updated NPT
    // may still reference them, so they must not be freed early.
    dom.allocs.extend_from_slice(&rec.log);
    if mapped.is_err() || added.is_err() {
        return Err(err(Errno::NoMem));
    }
    Ok(())
}

/// Disk image to serve from the domain's virtio-blk: `len` bytes at `gpa` in the caller's RAM
/// (`src`), copied straight into the disk frames (never through the kernel heap), inside a disk
/// of `cap_bytes` (`>= len`; the tail reads as zeroes).
pub struct DiskSrc<'a> {
    pub src: &'a gmem::Extents,
    pub gpa: u64,
    pub len: u64,
    pub cap_bytes: u64,
}

/// Copy the disk into freshly allocated frames and serve it from the domain's virtio-blk. The
/// frames are never mapped into the guest and are recorded in `dom.allocs` (even on failure),
/// so `Domain::destroy` frees all of them.
fn install_disk(dom: &mut Domain, hhdm: u64, disk: &DiskSrc) -> Result<(), i64> {
    let total = disk.cap_bytes.max(disk.len);
    if total == 0 {
        return Ok(());
    }
    let padded = total.next_multiple_of(4096);
    let mut rec = Recorder::new();
    let hpa = rec.alloc_zeroed_contiguous(padded / 4096, 1);
    dom.allocs.extend_from_slice(&rec.log);
    let Some(hpa) = hpa else {
        return Err(err(Errno::NoMem));
    };
    // SAFETY: `hpa..hpa+padded` was just allocated, is HHDM-mapped, and nothing else uses it.
    let frames =
        unsafe { core::slice::from_raw_parts_mut((hhdm + hpa) as *mut u8, padded as usize) };
    gmem::copy_from_guest(
        disk.src,
        &HhdmMem { hhdm },
        disk.gpa,
        &mut frames[..disk.len as usize],
    )
    .map_err(|_| err(Errno::Fault))?;
    // SAFETY: the frames stay allocated until `dom.allocs` is freed in `Domain::destroy`,
    // which also drops the virtio-blk holding this pointer.
    unsafe {
        dom.virtio
            .blk
            .set_readonly_disk(frames.as_mut_ptr(), ((total / 512 * 512) as usize).max(512))
    };
    Ok(())
}

fn put(dom: &Domain, hhdm: u64, gpa: u64, data: &[u8]) -> Result<(), i64> {
    gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, data)
        .map_err(|_| err(Errno::Fault))
}

/// Load a 64-bit Linux `bzImage` (+ optional initrd) into `dom` and point its vCPU at `startup_64`.
pub fn load_linux_guest(
    dom: &mut Domain,
    bzimage: &[u8],
    initrd: &[u8],
    cmdline: &[u8],
    disk: &DiskSrc,
) -> Result<(), i64> {
    dom.pci.set_linux_irq_lines();
    let hhdm = crate::hv::KernelFrames.phys_to_virt(0) as u64;
    // At least 64 MiB; a domain created with more RAM (up to 3 GiB, below PCI BAR4 0xFE00_0000)
    // keeps all of it.
    let ram = dom
        .extents
        .total_bytes()
        .max(LINUX_GUEST_RAM_BYTES as u64)
        .min(MAX_LINUX_GUEST_RAM_BYTES);

    // Validate everything before touching the domain.
    let parsed = linux_boot::parse_bzimage(bzimage).map_err(|_| err(Errno::Inval))?;
    // Card 43.0: every Linux guest gets the calibrated invariant TSC as its clocksource.
    // `tsc=reliable` keeps it selected across late init and `clocksource=tsc` overrides the
    // ACPI PM timer fallback, so clock_gettime() stays in vDSO with zero port-I/O exits.
    let mut cmdline = alloc::vec::Vec::from(cmdline);
    let has_needle = |buf: &[u8], needle: &[u8]| buf.windows(needle.len()).any(|w| w == needle);
    if !has_needle(&cmdline, b"clocksource=tsc") {
        cmdline.extend_from_slice(b" tsc=reliable clocksource=tsc");
    }
    let cmdline = cmdline.as_slice();
    if cmdline.len() >= MAX_CMDLINE {
        return Err(err(Errno::Inval));
    }
    // A non-relocatable kernel must run at its link address (`pref_address`) and needs an
    // `init_size` decompression window from there; keep the initrd above that window.
    let mut pb = [0u8; 8];
    pb.copy_from_slice(&bzimage[0x258..0x260]);
    let pref = u64::from_le_bytes(pb);
    // Images that leave `pref_address` zero (the synthetic guests) use the default load address.
    let (kernel_gpa, initrd_gpa_base) = if bzimage[0x234] == 0 && pref != 0 {
        let mut ib = [0u8; 4];
        ib.copy_from_slice(&bzimage[0x260..0x264]);
        let init_size = u32::from_le_bytes(ib) as u64;
        let window_end = (pref + init_size + 0x1f_ffff) & !0x1f_ffffu64;
        (pref, window_end.max(GUEST_INITRD_GPA))
    } else {
        (GUEST_KERNEL_GPA, GUEST_INITRD_GPA)
    };
    let entry_gpa = kernel_gpa + 0x200;
    let kernel_end = kernel_gpa + parsed.protected_mode.len() as u64;
    let initrd_end = initrd_gpa_base + initrd.len() as u64;
    if kernel_end > initrd_gpa_base || initrd_end > ram {
        return Err(err(Errno::Inval));
    }

    ensure_ram(dom, hhdm)?;
    install_disk(dom, hhdm, disk)?;

    // Flat 64-bit GDT: null, null, 64-bit code (0x10), data (0x18).
    let mut gdt = [0u8; 32];
    gdt[16..24].copy_from_slice(&0x00AF_9A00_0000_FFFFu64.to_le_bytes());
    gdt[24..32].copy_from_slice(&0x00CF_9200_0000_FFFFu64.to_le_bytes());
    put(dom, hhdm, GUEST_GDT_GPA, &gdt)?;

    // Identity page tables: PML4 -> PDPT -> PD0 (0..1 GiB) and optional PD1 (1..2 GiB).
    // Linux decompresses in low memory (< 1 GiB) and builds its full direct map from E820.
    put(
        dom,
        hhdm,
        GUEST_PML4_GPA,
        &(GUEST_PDPT_GPA | PT_P_RW).to_le_bytes(),
    )?;
    put(
        dom,
        hhdm,
        GUEST_PDPT_GPA,
        &(GUEST_PD_GPA | PT_P_RW).to_le_bytes(),
    )?;
    let total_2m = ram.div_ceil(1 << 21);
    let pd0_entries = total_2m.min(PD_MAX_ENTRIES);
    let mut pd = [0u8; (PD_MAX_ENTRIES * 8) as usize];
    for i in 0..pd0_entries {
        let e = (i << 21) | PT_P_RW_PS;
        pd[(i * 8) as usize..(i * 8 + 8) as usize].copy_from_slice(&e.to_le_bytes());
    }
    put(dom, hhdm, GUEST_PD_GPA, &pd[..(pd0_entries * 8) as usize])?;
    if total_2m > PD_MAX_ENTRIES {
        put(
            dom,
            hhdm,
            GUEST_PDPT_GPA + 8,
            &(GUEST_PD1_GPA | PT_P_RW).to_le_bytes(),
        )?;
        let pd1_entries = (total_2m - PD_MAX_ENTRIES).min(PD_MAX_ENTRIES);
        for i in 0..pd1_entries {
            let e = ((PD_MAX_ENTRIES + i) << 21) | PT_P_RW_PS;
            pd[(i * 8) as usize..(i * 8 + 8) as usize].copy_from_slice(&e.to_le_bytes());
        }
        put(dom, hhdm, GUEST_PD1_GPA, &pd[..(pd1_entries * 8) as usize])?;
    }

    // boot_params.
    // SAFETY: BootParams is plain-old-data; all-zero is a valid value.
    let mut bp: linux_boot::BootParams = unsafe { core::mem::zeroed() };
    let (initrd_gpa, initrd_len) = if initrd.is_empty() {
        (0, 0)
    } else {
        (initrd_gpa_base as u32, initrd.len() as u32)
    };
    linux_boot::init_boot_params(
        &mut bp,
        bzimage,
        ram as usize,
        GUEST_CMDLINE_GPA as u32,
        initrd_gpa,
        initrd_len,
    )
    .map_err(|_| err(Errno::Inval))?;
    // SAFETY: BootParams is repr(C) plain-old-data; the slice covers exactly the local `bp`.
    let bp_bytes = unsafe {
        core::slice::from_raw_parts(
            &bp as *const linux_boot::BootParams as *const u8,
            core::mem::size_of::<linux_boot::BootParams>(),
        )
    };
    put(dom, hhdm, GUEST_BOOT_PARAMS_GPA, bp_bytes)?;

    // ACPI tables (RSDP/XSDT/FADT/MADT) at 0xE0000 with `dom.nr_vcpus` enabled LAPICs.
    let mut acpi_blob = [0u8; linux_boot::acpi::ACPI_BLOB_BYTES];
    linux_boot::acpi::build_tables_for_vcpus(&mut acpi_blob, dom.nr_vcpus);
    put(dom, hhdm, linux_boot::acpi::ACPI_BASE_GPA, &acpi_blob)?;

    // Command line (NUL-terminated), kernel, initrd.
    put(dom, hhdm, GUEST_CMDLINE_GPA, cmdline)?;
    put(dom, hhdm, GUEST_CMDLINE_GPA + cmdline.len() as u64, &[0])?;
    put(dom, hhdm, kernel_gpa, parsed.protected_mode)?;
    if !initrd.is_empty() {
        put(dom, hhdm, initrd_gpa_base, initrd)?;
    }

    // vCPU entry state.
    {
        use svm_defs as d;
        let mut v = dom.vcpu.view();
        // A real kernel handles its own exceptions (#PF, #UD, ...): stop intercepting them.
        v.set_u32(d::OFF_INTERCEPT_EXC, 0);
        v.set_u64(d::OFF_RIP, entry_gpa);
        v.set_u64(d::OFF_RSP, GUEST_STACK_TOP);
        v.set_u64(d::OFF_RFLAGS, 0x2);
        v.set_u64(d::OFF_CR3, GUEST_PML4_GPA);
        v.set_seg(d::OFF_GDTR, 0, 0, 0x1F, GUEST_GDT_GPA);
        v.set_seg(d::OFF_CS, 0x10, d::ATTR_CODE64, 0xFFFF_FFFF, 0);
        v.set_seg(d::OFF_DS, 0x18, d::ATTR_DATA, 0xFFFF_FFFF, 0);
        v.set_seg(d::OFF_ES, 0x18, d::ATTR_DATA, 0xFFFF_FFFF, 0);
        v.set_seg(d::OFF_SS, 0x18, d::ATTR_DATA, 0xFFFF_FFFF, 0);
    }
    dom.vcpu.regs.rsi = GUEST_BOOT_PARAMS_GPA;
    dom.vcpu.enable_rdtsc_passthrough();
    for ap in &mut dom.ap_vcpus {
        ap.vcpu.view().set_u32(svm_defs::OFF_INTERCEPT_EXC, 0);
        ap.vcpu.enable_rdtsc_passthrough();
    }
    Ok(())
}
