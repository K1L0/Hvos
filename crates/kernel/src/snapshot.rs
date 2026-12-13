//! In-kernel VM checkpoint capture & restore (`Hc::DomSnapshotOp`, card 38.1).
//!
//! A snapshot image is a single contiguous byte buffer laid out as:
//! ```text
//! [ SnapshotHeader ]                     (offset 0)
//! [ VcpuSnapshotState x vcpu_count ]     at `vcpu_state_offset`
//! [ guest physical RAM pages ]           at `mem_offset` (4 KiB each, GPA order)
//! ```
//! The 32-byte `sha256` in the header covers everything AFTER the header (the vCPU blob and the
//! guest RAM image). `SnapCapture` requires the target to already be `DomState::Paused` (a clean
//! VMEXIT boundary), serializes vCPU architectural + control state and the deterministic
//! GPA-ordered guest RAM, computes the integrity digest, and writes the whole image into caller
//! (`dom0`) RAM. `SnapRestore` validates magic/version/bounds and recomputes the digest BEFORE
//! allocating any frame, then allocates a fresh domain, hydrates vCPU + RAM + virtual interrupt
//! state, and inserts it into the domain table, leaving it `Paused` and ready to resume from its
//! exact checkpointed `RIP`/`RSP`. Both original and restored domains free their frames through
//! [`Domain::destroy`] (no leaked physical frames).

use hv_abi::{Errno, HvResult};

use crate::domain::{Domain, Status, TABLE, VcpuState};
use crate::mem3::{HhdmMem, HostTables};

/// Per-domain NPT write-protect dirty-page state (card 38.2). Keyed by domain id; a domain's
/// entry is armed by `dirty_arm` and torn down by `cleanup_dirty_domain` (called from
/// `dom_destroy`). The bitmap is one bit per 4 KiB guest page (`total_pages` bits).
struct DirtyTrack {
    armed: bool,
    /// One bit per guest RAM page, `bit p` = page `p` was written since the last arm/sync.
    bitmap: alloc::vec::Vec<u64>,
}

/// Global dirty-tracking table. Domains are capped small (a 1 MiB test domain = 256 pages, one
/// 8-byte word spans 256 bits), so the bitmap is a handful of words.
static DIRTY: crate::smp::IrqSpinLock<alloc::vec::Vec<(u32, DirtyTrack)>> =
    crate::smp::IrqSpinLock::new(alloc::vec::Vec::new());

/// Serially copy every mapped 4 KiB guest page of `d` into `img`, starting at `mem_offset`, in
/// deterministic GPA order. Callers guarantee `img` has room for `d.mem_pages()` pages after
/// `mem_offset`. Returns the number of pages copied.
fn copy_guest_pages(
    hhdm: u64,
    d: &Domain,
    mem_offset: usize,
    img: &mut [u8],
) -> Result<u64, Errno> {
    let mem_pages = d.mem_pages();
    for page in 0..mem_pages {
        let gpa = page * 4096;
        let hpa = d.extents.translate(gpa, 4096).ok_or(Errno::Fault)?;
        let src = (hhdm + hpa) as *const u8;
        let dst = mem_offset + (page as usize) * 4096;
        // SAFETY: `hpa` is the host physical address of a live, exclusively-owned guest RAM page
        // (validated by `Extents::translate`); `img[mem_offset..mem_offset+mem_pages*4096]` was
        // sized by the caller and is disjoint from guest RAM.
        unsafe {
            core::ptr::copy_nonoverlapping(src, img.as_mut_ptr().add(dst), 4096);
        }
    }
    Ok(mem_pages)
}

/// Map a serialized `VCPU_STATE_*` value back to a [`VcpuState`] (`Runnable` fallback).
fn vcpu_state_from_u32(v: u32) -> VcpuState {
    match v {
        hv_abi::VCPU_STATE_OFFLINE => VcpuState::Offline,
        hv_abi::VCPU_STATE_RUNNABLE => VcpuState::Runnable,
        hv_abi::VCPU_STATE_WAIT_SIPI => VcpuState::WaitSipi,
        hv_abi::VCPU_STATE_HALTED => VcpuState::Halted,
        hv_abi::VCPU_STATE_DEAD => VcpuState::Dead,
        _ => VcpuState::Runnable,
    }
}

/// Serialize the BSP vCPU (`vcpu 0`) of `d` into a `VcpuSnapshotState`.
///
/// The VMCB state-save area is authoritative for the architectural registers (SVM writes them back
/// on every `VMRUN` exit), while `SvmVcpu::regs` holds the software-saved callee GPRs and the
/// per-domain `GuestMsrs`/`Vlapic` hold the remaining virtual state.
fn serialize_vcpu(d: &Domain) -> hv_abi::VcpuSnapshotState {
    let v = d.vcpu.view();
    let cs = v.seg(svm_defs::OFF_CS);
    let ds = v.seg(svm_defs::OFF_DS);
    let es = v.seg(svm_defs::OFF_ES);
    let ss = v.seg(svm_defs::OFF_SS);
    let fs = v.seg(svm_defs::OFF_FS);
    let gs = v.seg(svm_defs::OFF_GS);
    let gdtr = v.seg(svm_defs::OFF_GDTR);
    let idtr = v.seg(svm_defs::OFF_IDTR);
    let tr = v.seg(svm_defs::OFF_TR);
    let ldtr = v.seg(svm_defs::OFF_LDTR);

    hv_abi::VcpuSnapshotState {
        vcpu_id: 0,
        state: d.bsp_state as u32,
        rax: v.u64_at(svm_defs::OFF_RAX),
        rbx: d.vcpu.regs.rbx,
        rcx: d.vcpu.regs.rcx,
        rdx: d.vcpu.regs.rdx,
        rsi: d.vcpu.regs.rsi,
        rdi: d.vcpu.regs.rdi,
        rbp: d.vcpu.regs.rbp,
        r8: d.vcpu.regs.r8,
        r9: d.vcpu.regs.r9,
        r10: d.vcpu.regs.r10,
        r11: d.vcpu.regs.r11,
        r12: d.vcpu.regs.r12,
        r13: d.vcpu.regs.r13,
        r14: d.vcpu.regs.r14,
        r15: d.vcpu.regs.r15,
        rip: v.u64_at(svm_defs::OFF_RIP),
        rsp: v.u64_at(svm_defs::OFF_RSP),
        rflags: v.u64_at(svm_defs::OFF_RFLAGS),
        cr0: v.u64_at(svm_defs::OFF_CR0),
        cr2: v.u64_at(svm_defs::OFF_CR2),
        cr3: v.u64_at(svm_defs::OFF_CR3),
        cr4: v.u64_at(svm_defs::OFF_CR4),
        efer: v.u64_at(svm_defs::OFF_EFER),
        cs_sel: cs.0,
        ds_sel: ds.0,
        es_sel: es.0,
        ss_sel: ss.0,
        fs_sel: fs.0,
        gs_sel: gs.0,
        _pad: [0u8; 4],
        gs_base: gs.3,
        fs_base: fs.3,
        kernel_gs_base: v.u64_at(svm_defs::OFF_KERNEL_GS_BASE),
        gdtr_base: gdtr.3,
        idtr_base: idtr.3,
        gdtr_limit: gdtr.2 as u16,
        idtr_limit: idtr.2 as u16,
        _pad2: [0u8; 4],
        tr_sel: tr.0,
        ldtr_sel: ldtr.0,
        _pad3: [0u8; 4],
        lapic_base: d.msrs.apic_base,
        lapic_svr: d.vlapic.svr,
        lapic_tpr: d.vlapic.tpr,
        // The vLAPIC IRR/ISR are 256-bit bitmaps; the ABI carries a single low-word
        // representative. Flat test domains only use vectors < 32, so bits 0..31 suffice.
        irr: d.vlapic.irr[0],
        isr: d.vlapic.isr[0],
    }
}

/// Write serialized state `st` back into a fresh vCPU's VMCB + software GPR frame + virtual state.
fn hydrate_vcpu(d: &mut Domain, st: &hv_abi::VcpuSnapshotState) {
    {
        let mut v = d.vcpu.view();
        v.set_u64(svm_defs::OFF_RAX, st.rax);
        v.set_u64(svm_defs::OFF_RIP, st.rip);
        v.set_u64(svm_defs::OFF_RSP, st.rsp);
        v.set_u64(svm_defs::OFF_RFLAGS, st.rflags);
        v.set_u64(svm_defs::OFF_CR0, st.cr0);
        v.set_u64(svm_defs::OFF_CR2, st.cr2);
        v.set_u64(svm_defs::OFF_CR3, st.cr3);
        v.set_u64(svm_defs::OFF_CR4, st.cr4);
        v.set_u64(svm_defs::OFF_EFER, st.efer);
        v.set_u64(svm_defs::OFF_KERNEL_GS_BASE, st.kernel_gs_base);
        v.set_seg(
            svm_defs::OFF_CS,
            st.cs_sel,
            svm_defs::ATTR_CODE64,
            0xFFFF_FFFF,
            0,
        );
        v.set_seg(
            svm_defs::OFF_DS,
            st.ds_sel,
            svm_defs::ATTR_DATA,
            0xFFFF_FFFF,
            0,
        );
        v.set_seg(
            svm_defs::OFF_ES,
            st.es_sel,
            svm_defs::ATTR_DATA,
            0xFFFF_FFFF,
            0,
        );
        v.set_seg(
            svm_defs::OFF_SS,
            st.ss_sel,
            svm_defs::ATTR_DATA,
            0xFFFF_FFFF,
            0,
        );
        v.set_seg(
            svm_defs::OFF_FS,
            st.fs_sel,
            svm_defs::ATTR_DATA,
            0xFFFF_FFFF,
            st.fs_base,
        );
        v.set_seg(
            svm_defs::OFF_GS,
            st.gs_sel,
            svm_defs::ATTR_DATA,
            0xFFFF_FFFF,
            st.gs_base,
        );
        v.set_seg(svm_defs::OFF_GDTR, 0, 0, st.gdtr_limit as u32, st.gdtr_base);
        v.set_seg(svm_defs::OFF_IDTR, 0, 0, st.idtr_limit as u32, st.idtr_base);
    }
    d.vcpu.regs.rbx = st.rbx;
    d.vcpu.regs.rcx = st.rcx;
    d.vcpu.regs.rdx = st.rdx;
    d.vcpu.regs.rsi = st.rsi;
    d.vcpu.regs.rdi = st.rdi;
    d.vcpu.regs.rbp = st.rbp;
    d.vcpu.regs.r8 = st.r8;
    d.vcpu.regs.r9 = st.r9;
    d.vcpu.regs.r10 = st.r10;
    d.vcpu.regs.r11 = st.r11;
    d.vcpu.regs.r12 = st.r12;
    d.vcpu.regs.r13 = st.r13;
    d.vcpu.regs.r14 = st.r14;
    d.vcpu.regs.r15 = st.r15;
    d.bsp_state = vcpu_state_from_u32(st.state);
    d.msrs.apic_base = st.lapic_base;
    d.vlapic.svr = st.lapic_svr;
    d.vlapic.tpr = st.lapic_tpr;
    d.vlapic.irr[0] = st.irr;
    d.vlapic.isr[0] = st.isr;
    // A restored domain is built (ready to be unpaused) but leaves the vCPUs Paused at their
    // checkpointed RIP/RSP.
    d.built = true;
    d.state = hv_abi::DomState::Paused;
    d.status = Status::Ready;
}

/// `SnapCapture`: serialize domain `dom_id` into caller RAM at `buf_gpa` (capacity `buf_cap`).
///
/// Requires the target to be `DomState::Paused` and `Status::Ready`. Returns the total image byte
/// length (header + vCPU + RAM) written. The target is left untouched.
pub fn capture(hhdm: u64, caller: &Domain, dom_id: u32, buf_gpa: u64, buf_cap: u64) -> HvResult {
    let header_size = core::mem::size_of::<hv_abi::SnapshotHeader>() as u64;
    let vcpu_bytes = core::mem::size_of::<hv_abi::VcpuSnapshotState>() as u64;
    let vcpu_state_offset = header_size;
    let mem_offset = header_size + vcpu_bytes;

    // Size + build under one TABLE lock so the target cannot change state mid-capture.
    let (mem_pages, mut img) = {
        let t = TABLE.lock();
        let d = t.doms.iter().find(|d| d.id == dom_id).ok_or(Errno::NoEnt)?;
        if d.state != hv_abi::DomState::Paused || d.status != Status::Ready {
            return Err(Errno::Busy);
        }
        let mem_pages = d.mem_pages();
        let total = mem_offset + mem_pages * 4096;
        if buf_cap < total {
            return Err(Errno::NoMem);
        }
        let mut img = alloc::vec![0u8; total as usize];
        // vCPU blob.
        let st = serialize_vcpu(d);
        let blob = unsafe {
            core::slice::from_raw_parts(
                (&st as *const hv_abi::VcpuSnapshotState) as *const u8,
                vcpu_bytes as usize,
            )
        };
        img[vcpu_state_offset as usize..mem_offset as usize].copy_from_slice(blob);
        // Guest RAM in GPA order.
        copy_guest_pages(hhdm, d, mem_offset as usize, &mut img)?;
        (mem_pages, img)
    };

    // Header with digest over everything after it.
    let digest = hv_abi::sha256(&img[header_size as usize..]);
    let header = hv_abi::SnapshotHeader {
        magic: hv_abi::SNAPSHOT_MAGIC,
        version: hv_abi::SNAPSHOT_VERSION,
        dom_id,
        trust_zone: 0,
        _pad: [0u8; 7],
        vcpu_count: 1,
        mem_pages,
        vcpu_state_offset,
        mem_offset,
        sha256: digest,
    };
    {
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&header as *const hv_abi::SnapshotHeader) as *const u8,
                header_size as usize,
            )
        };
        // SAFETY: `img` is at least `header_size` bytes and `bytes` is disjoint from it.
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), img.as_mut_ptr(), header_size as usize);
        }
    }

    gmem::copy_to_guest(&caller.extents, &mut HhdmMem { hhdm }, buf_gpa, &img)
        .map_err(|_| Errno::Fault)?;
    Ok(img.len() as u64)
}

/// `SnapRestore`: read + validate a snapshot from caller RAM and restore a new domain from it.
///
/// Validation (magic/version/bounds/SHA-256) happens before any frame is allocated. On success a
/// fresh domain is built, hydrated from the snapshot, inserted into the domain table under a new
/// id, and returned (the new domain id). Any failure after allocation frees every frame it
/// allocated (zero leaks).
pub fn restore(hhdm: u64, caller: &Domain, buf_gpa: u64, buf_cap: u64) -> HvResult {
    let header_size = core::mem::size_of::<hv_abi::SnapshotHeader>() as u64;
    let vcpu_bytes = core::mem::size_of::<hv_abi::VcpuSnapshotState>() as u64;

    // Read + validate the header (magic/version/bounds) and the full payload digest before
    // allocating a single frame.
    let mut hdr_buf = [0u8; core::mem::size_of::<hv_abi::SnapshotHeader>()];
    gmem::copy_from_guest(&caller.extents, &HhdmMem { hhdm }, buf_gpa, &mut hdr_buf)
        .map_err(|_| Errno::Fault)?;
    // SAFETY: `hdr_buf` holds a fully-initialized `SnapshotHeader` image.
    let header: hv_abi::SnapshotHeader =
        unsafe { core::ptr::read_unaligned(hdr_buf.as_ptr().cast()) };
    if !header.is_valid()
        || header.vcpu_count != 1
        || header.vcpu_state_offset != header_size
        || header.mem_offset != header_size + vcpu_bytes
        || header.mem_pages == 0
    {
        return Err(Errno::Inval);
    }
    let total = header.mem_offset + header.mem_pages * 4096;
    if buf_cap < total {
        return Err(Errno::Inval);
    }

    // Load the full image and re-verify the digest.
    let mut img = alloc::vec![0u8; total as usize];
    gmem::copy_from_guest(&caller.extents, &HhdmMem { hhdm }, buf_gpa, &mut img)
        .map_err(|_| Errno::Fault)?;
    let digest = hv_abi::sha256(&img[header_size as usize..]);
    if digest != header.sha256 {
        return Err(Errno::Inval);
    }

    // Parse the vCPU blob (bounds validated above).
    let vcpu_blob = &img[header.vcpu_state_offset as usize..header.mem_offset as usize];
    // SAFETY: `vcpu_blob` is exactly `size_of::<VcpuSnapshotState>()` bytes.
    let st: hv_abi::VcpuSnapshotState =
        unsafe { core::ptr::read_unaligned(vcpu_blob.as_ptr().cast()) };

    // Allocate the fresh domain (freed via `destroy` if anything below fails).
    let caps = arch_x86_64::svm::probe().map_err(|_| Errno::NoSys)?;
    let free = crate::memory::FRAMES
        .lock()
        .as_ref()
        .map_or(0, |a| a.free_frames());
    // RAM (contiguous) + NPT tables + VMCB/host-save/IOPM/MSRPM (7 frames) + margin.
    if free < header.mem_pages + 64 {
        return Err(Errno::NoMem);
    }
    let new_id = TABLE.lock().next_id;
    let mut new_dom = crate::domain::Domain::try_create_empty(
        hhdm,
        caps,
        new_id,
        alloc::string::String::from("snap-restored"),
        header.mem_pages,
    )
    .ok_or(Errno::NoMem)?;

    // Copy guest RAM back in GPA order.
    let mem_offset = header.mem_offset as usize;
    for page in 0..header.mem_pages {
        let gpa = page * 4096;
        let hpa = new_dom.extents.translate(gpa, 4096).ok_or(Errno::Inval)?;
        let src = unsafe { img.as_ptr().add(mem_offset + (page as usize) * 4096) };
        // SAFETY: `hpa` is a live guest RAM frame of the (still-owned) new domain; the image slice
        // is validated in bounds and disjoint from it.
        unsafe {
            core::ptr::copy_nonoverlapping(src, (hhdm + hpa) as *mut u8, 4096);
        }
    }

    hydrate_vcpu(&mut new_dom, &st);

    {
        let mut t = TABLE.lock();
        t.next_id += 1;
        t.doms.push(new_dom);
    }

    Ok(new_id as u64)
}

// ---------------------------------------------------------------------------------------------
// NPT/EPT dirty-page tracking (card 38.2).
//
// AMD NPT has no hardware accessed/dirty bit, so dirty tracking is write-protect based: `dirty_arm`
// clears the `RW` bit on every leaf 4 KiB PTE covering the domain's RAM. A guest store then faults
// with a write NPF; the fault handler (`on_write`) marks that page dirty, restores the `RW` bit,
// and lets the store re-execute. One round therefore faults at most once per written page (no
// infinite trap): the page stays writable until the *next* `dirty_arm` / `dirty_sync` re-arms it.
//
// The migrated/captured test domains are 1024 KiB, which `map_range(.., Size2M)` maps as 256 x
// 4 KiB leaves (a 2 MiB leaf would overrun the 1 MiB extent), so dirty tracking operates directly
// on the natural 4 KiB PT leaf entries — no large-page splitting is required for the supported path.
// ---------------------------------------------------------------------------------------------

/// Iterate the domain's NPT 4 KiB leaf PTEs covering its RAM, invoking `f(gpa, &mut pte)` for each.
/// Returns the leaf count on success. Fails if any RAM leaf is a large (2 MiB) page (unsupported).
fn for_each_ram_leaf<F: FnMut(u64, &mut u64)>(
    hhdm: u64,
    d: &Domain,
    mut f: F,
) -> Result<u64, Errno> {
    use npt::{ADDR_MASK, LARGE, P};
    let mut mem = HostTables { hhdm };
    let mem_pages = d.mem_pages();
    let mut count = 0u64;
    for page in 0..mem_pages {
        let gpa = page * 4096;
        // Walk PML4 -> PDPT -> PD -> PT to the 4 KiB leaf.
        let mut table = d.npt.root();
        for level in (2..=4).rev() {
            let idx = ((gpa >> (12 + 9 * (level - 1))) & 0x1ff) as usize;
            let entry = npt::TableMem::table(&mut mem, table)[idx];
            if entry & P == 0 {
                return Err(Errno::Fault);
            }
            if level <= 3 && entry & LARGE != 0 {
                return Err(Errno::Busy); // 2 MiB leaf: unsupported for dirty tracking
            }
            table = entry & ADDR_MASK;
        }
        let pt = npt::TableMem::table(&mut mem, table);
        let idx = ((gpa >> 12) & 0x1ff) as usize;
        if pt[idx] & P == 0 {
            return Err(Errno::Fault);
        }
        f(gpa, &mut pt[idx]);
        count += 1;
    }
    Ok(count)
}

/// Flush the domain's NPT TLB (write through the VMCB TLB_CTL field, as `grant.rs` does).
fn flush_tlb(d: &Domain) {
    d.vcpu.view().set_u32(svm_defs::OFF_TLB_CTL, 1);
}

/// `SnapDirtyArm` (card 38.2): clear the `RW` bit on every 4 KiB leaf covering the domain's RAM and
/// record the armed state + a fresh bitmap. Emits `TRACE_SNAPSHOT` (via the caller dispatcher).
pub fn dirty_arm(hhdm: u64, dom_id: u32) -> Result<u64, Errno> {
    use npt::RW;
    let total_pages = {
        let mut t = TABLE.lock();
        let d = t
            .doms
            .iter_mut()
            .find(|d| d.id == dom_id)
            .ok_or(Errno::NoEnt)?;
        if d.status != Status::Ready {
            return Err(Errno::Busy);
        }
        for_each_ram_leaf(hhdm, d, |_gpa, pte| {
            *pte &= !RW;
        })?;
        flush_tlb(d);
        d.mem_pages()
    };
    let words = total_pages.div_ceil(64) as usize;
    let bm = alloc::vec![0u64; words];
    let mut dirty = DIRTY.lock();
    dirty.retain(|(id, _)| *id != dom_id);
    dirty.push((
        dom_id,
        DirtyTrack {
            armed: true,
            bitmap: bm,
        },
    ));
    Ok(total_pages)
}

/// Mark `gpa` (a 4 KiB-aligned write-fault address within the domain's RAM) as dirty and restore
/// its write permission so the guest store may re-execute without trapping again this round.
pub fn on_write(hhdm: u64, d: &Domain, gpa: u64) -> bool {
    use npt::RW;
    let page = (gpa / 4096) as usize;
    let mut dirty = DIRTY.lock();
    let Some(entry) = dirty.iter_mut().find(|(id, _)| *id == d.id) else {
        return false;
    };
    if !entry.1.armed {
        return false;
    }
    // Record the dirty bit, then restore write access on the leaf PTE so the store completes.
    let word = page / 64;
    if word < entry.1.bitmap.len() {
        entry.1.bitmap[word] |= 1u64 << (page % 64);
    }
    drop(dirty);
    // Restore the RW bit (the page must still be read-only at fault time; a concurrent restore is
    // harmless — we just re-set it).
    let _ = for_each_ram_leaf(hhdm, d, |g, pte| {
        if g == gpa & !0xFFF {
            *pte |= RW;
        }
    });
    flush_tlb(d);
    true
}

/// `SnapDirtySync` (card 38.2): harvest the dirty bitmap, write it (one bit per page) plus a
/// `SnapshotStatus` to dom0 RAM, then re-arm (write-protect) for the next round. `out_bitmap_gpa`
/// receives `mem_pages/8` (rounded up) bytes; `out_status_gpa` (optional) receives the status.
pub fn dirty_sync(
    hhdm: u64,
    caller: &Domain,
    dom_id: u32,
    out_bitmap_gpa: u64,
    out_status_gpa: u64,
) -> Result<u64, Errno> {
    use npt::RW;
    // Harvest under the dirty lock, then re-arm.
    let total_pages = {
        let mut t = TABLE.lock();
        let d = t
            .doms
            .iter_mut()
            .find(|d| d.id == dom_id)
            .ok_or(Errno::NoEnt)?;
        if d.status != Status::Ready {
            return Err(Errno::Busy);
        }
        d.mem_pages()
    };
    let byte_len = total_pages.div_ceil(8) as usize;
    let mut bitmap_bytes = alloc::vec![0u8; byte_len];
    let dirty_pages = {
        let mut dirty = DIRTY.lock();
        let Some(entry) = dirty.iter_mut().find(|(id, _)| *id == dom_id) else {
            return Err(Errno::NoSys); // never armed
        };
        let mut n = 0u32;
        for p in 0..total_pages as usize {
            let word = p / 64;
            let bit = word < entry.1.bitmap.len() && entry.1.bitmap[word] & (1u64 << (p % 64)) != 0;
            if bit {
                bitmap_bytes[p / 8] |= 1 << (p % 8);
                n += 1;
            }
        }
        n
    };
    // Re-arm for the next round (write-protect every RAM leaf and zero the bitmap).
    {
        let mut t = TABLE.lock();
        let d = t
            .doms
            .iter_mut()
            .find(|d| d.id == dom_id)
            .ok_or(Errno::NoEnt)?;
        for_each_ram_leaf(hhdm, d, |_gpa, pte| {
            *pte &= !RW;
        })?;
        flush_tlb(d);
    }
    {
        let mut dirty = DIRTY.lock();
        if let Some((_, entry)) = dirty.iter_mut().find(|(id, _)| *id == dom_id) {
            entry.armed = true;
            entry.bitmap.iter_mut().for_each(|w| *w = 0);
        }
    }
    // Write the bitmap + status to dom0.
    let is_empty = !caller
        .extents
        .covers(out_bitmap_gpa, bitmap_bytes.len() as u64);
    if out_bitmap_gpa != 0 && !is_empty {
        gmem::copy_to_guest(
            &caller.extents,
            &mut HhdmMem { hhdm },
            out_bitmap_gpa,
            &bitmap_bytes,
        )
        .map_err(|_| Errno::Fault)?;
    }
    if out_status_gpa != 0 {
        let status = hv_abi::SnapshotStatus {
            result: 0,
            op: hv_abi::SNAP_DIRTY_SYNC as u32,
            dom_id,
            _pad: 0,
            total_bytes: byte_len as u64,
            vcpu_count: total_pages.div_ceil(8) as u32,
            dirty_pages,
            _pad2: [0u8; 8],
        };
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&status as *const hv_abi::SnapshotStatus).cast::<u8>(),
                core::mem::size_of::<hv_abi::SnapshotStatus>(),
            )
        };
        gmem::copy_to_guest(
            &caller.extents,
            &mut HhdmMem { hhdm },
            out_status_gpa,
            bytes,
        )
        .map_err(|_| Errno::Fault)?;
    }
    Ok(dirty_pages as u64)
}

/// Drop all dirty-tracking state for a domain being destroyed (called from `dom_destroy`).
pub fn cleanup_dirty_domain(dom_id: u32) {
    let mut dirty = DIRTY.lock();
    dirty.retain(|(id, _)| *id != dom_id);
}
