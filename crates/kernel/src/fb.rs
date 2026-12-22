//! Host (Limine) framebuffer access for the virtio-gpu scanout blit, early boot GOP console,
//! and lock-free bare-metal panic banner rendering (Batch 51).

use core::arch::asm;
use core::fmt::{self, Write as _};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use virtio_modern::gpu2d::{CursorOverlay, EarlyFbConsole, HostFb};

/// Raw sanitized GOP framebuffer dimensions captured at `fb::init`.
static RAW_W: AtomicU32 = AtomicU32::new(0);
static RAW_H: AtomicU32 = AtomicU32::new(0);
/// Effective host framebuffer dimensions after applying `hvos_fb_max` / bare-metal 4K cap.
/// `0` means `fb::init` has not run yet (falls back to raw sanitized GOP dimensions).
static EFF_W: AtomicU32 = AtomicU32::new(0);
static EFF_H: AtomicU32 = AtomicU32::new(0);
/// Active integer display scale factor (`1..=4`) and centered destination offset in raw GOP px.
static FB_SCALE: AtomicU32 = AtomicU32::new(1);
static FB_DST_X: AtomicU32 = AtomicU32::new(0);
static FB_DST_Y: AtomicU32 = AtomicU32::new(0);
/// Contiguous RAM shadow buffer (`eff_w * eff_h * 4` bytes, HHDM virtual pointer) backing
/// `HostFb::shadow` so `blit_tiled` and `CursorOverlay` never read uncached PCIe VRAM.
static SHADOW_PTR: AtomicU64 = AtomicU64::new(0);
static SHADOW_LEN: AtomicU64 = AtomicU64::new(0);

/// Maximum RAM shadow size allocated at boot (16 MiB = covers up to 2560x1440x32bpp).
const MAX_SHADOW_BYTES: usize = 16 * 1024 * 1024;
/// Reserve at least 64 MiB of free frames before taking a contiguous shadow buffer.
const MIN_FREE_FRAMES_AFTER_SHADOW: u64 = 16 * 1024;

const PTE_P: u64 = 1;
const PTE_RW: u64 = 1 << 1;
const PTE_PWT: u64 = 1 << 3;
const PTE_PCD: u64 = 1 << 4;
const PTE_PS: u64 = 1 << 7;
const PTE_PAT_4K: u64 = 1 << 7;
const PTE_PAT_LARGE: u64 = 1 << 12;
const PTE_ADDR: u64 = 0x000F_FFFF_FFFF_F000;

fn pat_type_name(pat_msr: u64, pat_idx: usize) -> &'static str {
    match (pat_msr >> (pat_idx * 8)) & 0xFF {
        0 => "UC",
        1 => "WC",
        4 => "WT",
        5 => "WP",
        6 => "WB",
        7 => "UC-",
        _ => "?",
    }
}

fn alloc_zero_pt_frame(hhdm: u64) -> Option<u64> {
    let pa = crate::memory::FRAMES.lock().as_mut()?.alloc()?;
    // SAFETY: `pa` is a freshly allocated 4 KiB physical frame mapped via HHDM.
    unsafe {
        core::ptr::write_bytes((hhdm + pa) as *mut u8, 0, 4096);
    }
    Some(pa)
}

/// Walk the live host page tables for `va` and decode its effective PAT memory-type name.
fn inspect_page_attr(hhdm: u64, va: u64, pat_msr: u64) -> &'static str {
    // SAFETY: reading host CR3 at CPL 0 is side-effect free.
    let pml4_pa = unsafe { arch_x86_64::cpu::read_cr3() } & PTE_ADDR;
    let pml4_idx = (va >> 39) & 0x1FF;
    // SAFETY: valid HHDM-mapped L4 entry.
    let pml4e = unsafe { read_volatile((hhdm + pml4_pa + pml4_idx * 8) as *const u64) };
    if pml4e & PTE_P == 0 {
        return "UNMAPPED";
    }
    let pdpt_pa = pml4e & PTE_ADDR;
    let pdpt_idx = (va >> 30) & 0x1FF;
    // SAFETY: valid HHDM-mapped L3 entry.
    let pdpte = unsafe { read_volatile((hhdm + pdpt_pa + pdpt_idx * 8) as *const u64) };
    if pdpte & PTE_P == 0 {
        return "UNMAPPED";
    }
    if pdpte & PTE_PS != 0 {
        let idx =
            ((((pdpte >> 12) & 1) << 2) | (((pdpte >> 4) & 1) << 1) | ((pdpte >> 3) & 1)) as usize;
        return pat_type_name(pat_msr, idx);
    }
    let pd_pa = pdpte & PTE_ADDR;
    let pd_idx = (va >> 21) & 0x1FF;
    // SAFETY: valid HHDM-mapped L2 entry.
    let pde = unsafe { read_volatile((hhdm + pd_pa + pd_idx * 8) as *const u64) };
    if pde & PTE_P == 0 {
        return "UNMAPPED";
    }
    if pde & PTE_PS != 0 {
        let idx = ((((pde >> 12) & 1) << 2) | (((pde >> 4) & 1) << 1) | ((pde >> 3) & 1)) as usize;
        return pat_type_name(pat_msr, idx);
    }
    let pt_pa = pde & PTE_ADDR;
    let pt_idx = (va >> 12) & 0x1FF;
    // SAFETY: valid HHDM-mapped L1 entry.
    let pte = unsafe { read_volatile((hhdm + pt_pa + pt_idx * 8) as *const u64) };
    if pte & PTE_P == 0 {
        return "UNMAPPED";
    }
    let idx = ((((pte >> 7) & 1) << 2) | (((pte >> 4) & 1) << 1) | ((pte >> 3) & 1)) as usize;
    pat_type_name(pat_msr, idx)
}

/// Remap `[fb_va .. fb_va + fb_len)` to PAT index 1 (`PWT=1, PCD=0, PAT=0` = Write-Combining).
/// Splits 1 GiB or 2 MiB huge pages only if a leaf partially extends beyond the framebuffer.
/// Returns `(updated_pages, before_attr_name, after_attr_name)`.
fn remap_fb_wc(
    hhdm: u64,
    fb_va: u64,
    fb_len: u64,
    orig_pat: u64,
    new_pat: u64,
) -> (u64, &'static str, &'static str) {
    let va_start = fb_va & !0xFFF;
    let va_end = fb_va.saturating_add(fb_len).saturating_add(0xFFF) & !0xFFF;
    if va_end <= va_start {
        return (0, "none", "none");
    }
    // SAFETY: reading host CR3 at CPL 0 is side-effect free.
    let pml4_pa = unsafe { arch_x86_64::cpu::read_cr3() } & PTE_ADDR;
    let mut va = va_start;
    let mut updated = 0u64;
    let mut before_name: Option<&'static str> = None;

    while va < va_end {
        let pml4_idx = (va >> 39) & 0x1FF;
        let pml4e_ptr = (hhdm + pml4_pa + pml4_idx * 8) as *mut u64;
        // SAFETY: `pml4e_ptr` points to a valid L4 page-table entry in HHDM.
        let pml4e = unsafe { read_volatile(pml4e_ptr) };
        if pml4e & PTE_P == 0 {
            break;
        }

        let pdpt_pa = pml4e & PTE_ADDR;
        let pdpt_idx = (va >> 30) & 0x1FF;
        let pdpte_ptr = (hhdm + pdpt_pa + pdpt_idx * 8) as *mut u64;
        // SAFETY: `pdpte_ptr` points to a valid L3 page-table entry in HHDM.
        let pdpte = unsafe { read_volatile(pdpte_ptr) };
        if pdpte & PTE_P == 0 {
            break;
        }
        if pdpte & PTE_PS != 0 {
            let page_start = va & !0x3FFF_FFFF;
            let page_end = page_start + 0x4000_0000;
            if before_name.is_none() {
                let idx = ((((pdpte >> 12) & 1) << 2)
                    | (((pdpte >> 4) & 1) << 1)
                    | ((pdpte >> 3) & 1)) as usize;
                before_name = Some(pat_type_name(orig_pat, idx));
            }
            if page_start >= va_start && page_end <= va_end {
                let new_e = (pdpte & !(PTE_PCD | PTE_PAT_LARGE)) | PTE_PWT;
                // SAFETY: updating the 1 GiB leaf attribute to WC (PAT1) preserves the physical mapping.
                unsafe {
                    write_volatile(pdpte_ptr, new_e);
                    asm!("invlpg [{}]", in(reg) va, options(nostack));
                }
                updated += 1;
                va = page_end;
                continue;
            }
            // Split 1 GiB page into 512 x 2 MiB pages so non-FB neighbors keep their attributes.
            let Some(pd_pa) = alloc_zero_pt_frame(hhdm) else {
                break;
            };
            let base = pdpte & 0x000F_FFFF_C000_0000;
            let flags = pdpte
                & (PTE_P
                    | PTE_RW
                    | (1 << 2)
                    | PTE_PWT
                    | PTE_PCD
                    | (1 << 5)
                    | (1 << 6)
                    | (1 << 8)
                    | PTE_PAT_LARGE
                    | (1 << 63));
            let pd_ptr = (hhdm + pd_pa) as *mut u64;
            for i in 0..512u64 {
                // SAFETY: `pd_pa` is a freshly allocated 4 KiB page directory.
                unsafe {
                    write_volatile(
                        pd_ptr.add(i as usize),
                        (base + i * 0x20_0000) | flags | PTE_PS,
                    );
                }
            }
            // SAFETY: replacing the 1 GiB leaf with an equivalent L2 directory table and
            // invalidating the stale 1 GiB TLB translation for `va`.
            unsafe {
                write_volatile(pdpte_ptr, pd_pa | PTE_P | PTE_RW);
                asm!("invlpg [{}]", in(reg) va, options(nostack));
            }
            continue;
        }

        let pd_pa = pdpte & PTE_ADDR;
        let pd_idx = (va >> 21) & 0x1FF;
        let pde_ptr = (hhdm + pd_pa + pd_idx * 8) as *mut u64;
        // SAFETY: `pde_ptr` points to a valid L2 page-directory entry in HHDM.
        let pde = unsafe { read_volatile(pde_ptr) };
        if pde & PTE_P == 0 {
            break;
        }
        if pde & PTE_PS != 0 {
            let page_start = va & !0x1F_FFFF;
            let page_end = page_start + 0x20_0000;
            if before_name.is_none() {
                let idx = ((((pde >> 12) & 1) << 2) | (((pde >> 4) & 1) << 1) | ((pde >> 3) & 1))
                    as usize;
                before_name = Some(pat_type_name(orig_pat, idx));
            }
            if page_start >= va_start && page_end <= va_end {
                let new_e = (pde & !(PTE_PCD | PTE_PAT_LARGE)) | PTE_PWT;
                // SAFETY: updating the 2 MiB leaf attribute to WC (PAT1) preserves the physical mapping.
                unsafe {
                    write_volatile(pde_ptr, new_e);
                    asm!("invlpg [{}]", in(reg) va, options(nostack));
                }
                updated += 1;
                va = page_end;
                continue;
            }
            // Split 2 MiB page into 512 x 4 KiB pages.
            let Some(pt_pa) = alloc_zero_pt_frame(hhdm) else {
                break;
            };
            let base = pde & 0x000F_FFFF_FFE0_0000;
            let pat_4k = if (pde & PTE_PAT_LARGE) != 0 {
                PTE_PAT_4K
            } else {
                0
            };
            let flags = (pde
                & (PTE_P
                    | PTE_RW
                    | (1 << 2)
                    | PTE_PWT
                    | PTE_PCD
                    | (1 << 5)
                    | (1 << 6)
                    | (1 << 8)
                    | (1 << 63)))
                | pat_4k;
            let pt_ptr = (hhdm + pt_pa) as *mut u64;
            for i in 0..512u64 {
                // SAFETY: `pt_pa` is a freshly allocated 4 KiB page table.
                unsafe {
                    write_volatile(pt_ptr.add(i as usize), (base + i * 0x1000) | flags);
                }
            }
            // SAFETY: replacing the 2 MiB leaf with an equivalent L1 page table and
            // invalidating the stale 2 MiB TLB translation for `va`.
            unsafe {
                write_volatile(pde_ptr, pt_pa | PTE_P | PTE_RW);
                asm!("invlpg [{}]", in(reg) va, options(nostack));
            }
            continue;
        }

        let pt_pa = pde & PTE_ADDR;
        let pt_idx = (va >> 12) & 0x1FF;
        let pte_ptr = (hhdm + pt_pa + pt_idx * 8) as *mut u64;
        // SAFETY: `pte_ptr` points to a valid L1 page-table entry in HHDM.
        let pte = unsafe { read_volatile(pte_ptr) };
        if pte & PTE_P == 0 {
            break;
        }
        if before_name.is_none() {
            let idx =
                ((((pte >> 7) & 1) << 2) | (((pte >> 4) & 1) << 1) | ((pte >> 3) & 1)) as usize;
            before_name = Some(pat_type_name(orig_pat, idx));
        }
        let new_e = (pte & !(PTE_PCD | PTE_PAT_4K)) | PTE_PWT;
        // SAFETY: updating the 4 KiB leaf attribute to WC (PAT1) preserves the physical mapping.
        unsafe {
            write_volatile(pte_ptr, new_e);
            asm!("invlpg [{}]", in(reg) va, options(nostack));
        }
        updated += 1;
        va += 0x1000;
    }

    // SAFETY: flushing all global and non-global TLB entries after page-table attribute updates.
    unsafe {
        arch_x86_64::cpu::flush_tlb_all();
    }

    // Read back start, mid, and end PTEs so a partial remap or UC fallback can never go silent.
    let before = before_name.unwrap_or("?");
    let mid = (va_start + ((va_end - va_start) / 2)) & !0xFFF;
    let last = va_end - 0x1000;
    let a0 = inspect_page_attr(hhdm, va_start, new_pat);
    let a1 = inspect_page_attr(hhdm, mid, new_pat);
    let a2 = inspect_page_attr(hhdm, last, new_pat);
    let after = if va >= va_end && updated > 0 && a0 == "WC" && a1 == "WC" && a2 == "WC" {
        "WC"
    } else if a0 != "WC" {
        a0
    } else if a1 != "WC" {
        a1
    } else if a2 != "WC" {
        a2
    } else {
        "PARTIAL"
    };
    (updated, before, after)
}

/// Initialize the host GOP framebuffer:
/// 1. Program `IA32_PAT` entry 1 = Write-Combining (WC) and remap the GOP framebuffer pages WC.
/// 2. Apply `hvos_fb_max=WxH` / `hvos_fb_cap=WxH` (and bare-metal 4K -> 1280x720 fallback)
///    plus `hvos_fb_scale=auto|1|2|3` integer scaling & centering.
/// 3. Allocate a contiguous RAM shadow buffer so `blit_tiled` / cursor never read PCIe VRAM.
pub fn init(hhdm: u64) {
    // SAFETY: reading `IA32_PAT` when PAT is supported is side-effect free at CPL 0.
    let orig_pat = if (core::arch::x86_64::__cpuid(1).edx & (1 << 16)) != 0 {
        unsafe { arch_x86_64::cpu::rdmsr(arch_x86_64::cpu::IA32_PAT_MSR) }
    } else {
        0x0007_0406_0007_0406
    };
    let pat_wc = arch_x86_64::cpu::enable_pat_wc();

    let Some(fb) = crate::boot::FRAMEBUFFER
        .response()
        .and_then(|r| r.framebuffers().first().copied())
        .filter(|fb| fb.bpp == 32)
    else {
        return;
    };

    // SAFETY: single-threaded early boot before `smp::init`; framebuffer slice is owned here.
    let pixels = unsafe { fb.as_slice_mut() };
    let Some((raw_w, raw_h, pitch)) =
        virtio_modern::gpu2d::sanitize_host_fb(pixels.len(), fb.width, fb.height, fb.pitch)
    else {
        return;
    };

    let fb_va = pixels.as_ptr() as u64;
    let fb_len = u64::from(pitch) * u64::from(raw_h);
    let (wc_pages, before_attr, after_attr) = if let Some(new_pat) = pat_wc {
        remap_fb_wc(hhdm, fb_va, fb_len, orig_pat, new_pat)
    } else {
        let cur = inspect_page_attr(hhdm, fb_va, orig_pat);
        (0, cur, cur)
    };

    let flags = crate::boot::boot_flags();
    let hypervisor = arch_x86_64::cpu::is_hypervisor();
    let (eff_w, eff_h) = hv_abi::boot_policy::effective_fb_dims(raw_w, raw_h, flags, hypervisor);
    let layout = hv_abi::boot_policy::compute_fb_scale(raw_w, raw_h, eff_w, eff_h, flags.fb_scale);
    RAW_W.store(raw_w, Ordering::Release);
    RAW_H.store(raw_h, Ordering::Release);
    EFF_W.store(eff_w, Ordering::Release);
    EFF_H.store(eff_h, Ordering::Release);
    FB_SCALE.store(layout.scale, Ordering::Release);
    FB_DST_X.store(layout.dst_x, Ordering::Release);
    FB_DST_Y.store(layout.dst_y, Ordering::Release);

    // Clear the full raw GOP surface once with sequential WC writes so unused margins stay black.
    if eff_w < raw_w || eff_h < raw_h {
        let len = (u64::from(pitch) * u64::from(raw_h)) as usize;
        let n = len.min(pixels.len());
        pixels[..n].fill(0);
    }

    // Allocate a compact RAM shadow (`eff_w * eff_h * 4` bytes) for zero-VRAM-read blitting.
    let shadow_bytes = (eff_w as usize)
        .saturating_mul(eff_h as usize)
        .saturating_mul(4);
    let mut shadow_kib = 0usize;
    if shadow_bytes > 0 && shadow_bytes <= MAX_SHADOW_BYTES {
        let pages = shadow_bytes.div_ceil(4096) as u64;
        let shadow_pa = {
            let mut guard = crate::memory::FRAMES.lock();
            if let Some(alloc) = guard.as_mut() {
                if alloc.free_frames() > pages + MIN_FREE_FRAMES_AFTER_SHADOW {
                    alloc.alloc_contiguous(pages, 1)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(pa) = shadow_pa {
            let va = hhdm + pa;
            // SAFETY: `pa` is a freshly allocated contiguous `pages * 4096` byte RAM region.
            unsafe {
                core::ptr::write_bytes(va as *mut u8, 0, shadow_bytes);
            }
            SHADOW_PTR.store(va, Ordering::Release);
            SHADOW_LEN.store(shadow_bytes as u64, Ordering::Release);
            shadow_kib = shadow_bytes / 1024;
        }
    }

    arch_x86_64::serial_println!(
        "[fb] GOP {}x{}@32bpp eff={}x{} scale={}x dst=({},{}) pitch={} map={}->{} pages={} pat={:#x} shadow={}KiB",
        raw_w,
        raw_h,
        eff_w,
        eff_h,
        layout.scale,
        layout.dst_x,
        layout.dst_y,
        pitch,
        before_attr,
        after_attr,
        wc_pages,
        pat_wc.unwrap_or(orig_pat),
        shadow_kib
    );
    if after_attr != "WC" {
        arch_x86_64::serial_println!(
            "[fb] warning: GOP WC remap incomplete (map={}->{}, pages={})",
            before_attr,
            after_attr,
            wc_pages
        );
    }
}

/// Query current `(scale, dst_x, dst_y)` if a host GOP framebuffer is active.
pub fn scale_info() -> Option<(u32, u32, u32)> {
    if RAW_W.load(Ordering::Acquire) == 0 {
        return None;
    }
    Some((
        FB_SCALE.load(Ordering::Acquire).max(1),
        FB_DST_X.load(Ordering::Acquire),
        FB_DST_Y.load(Ordering::Acquire),
    ))
}

/// Update the integer display scale at runtime (`mode = 0` for `auto`, `1..=3` for fixed scale).
/// Clears the full physical GOP surface, applies the new centered layout, and repaints from the
/// RAM shadow buffer (or text console when active) with zero VRAM reads.
pub fn set_scale(mode: u32) -> Option<(u32, u32, u32)> {
    let raw_w = RAW_W.load(Ordering::Acquire);
    let raw_h = RAW_H.load(Ordering::Acquire);
    let eff_w = EFF_W.load(Ordering::Acquire);
    let eff_h = EFF_H.load(Ordering::Acquire);
    if raw_w == 0 || raw_h == 0 || eff_w == 0 || eff_h == 0 {
        return None;
    }
    let pref = match mode {
        0 => hv_abi::boot_policy::FbScalePref::Auto,
        1..=3 => hv_abi::boot_policy::FbScalePref::Fixed(mode),
        _ => return None,
    };
    let layout = hv_abi::boot_policy::compute_fb_scale(raw_w, raw_h, eff_w, eff_h, pref);
    with_locked_fb(|opt| {
        let Some((c, fb)) = opt else { return None };
        c.lift(fb);
        let clear_len = (u64::from(fb.pitch) * u64::from(raw_h)) as usize;
        let n = clear_len.min(fb.pixels.len());
        fb.pixels[..n].fill(0);
        FB_SCALE.store(layout.scale, Ordering::Release);
        FB_DST_X.store(layout.dst_x, Ordering::Release);
        FB_DST_Y.store(layout.dst_y, Ordering::Release);
        fb.scale = layout.scale;
        fb.dst_x = layout.dst_x;
        fb.dst_y = layout.dst_y;
        if fb.shadow.is_some() {
            fb.flush_shadow_to_vram();
        } else if console_active() {
            let mut st = EARLY_CONSOLE.lock();
            st.con.invalidate();
            st.con.repaint(fb);
        }
        c.compose(fb);
        Some((layout.scale, layout.dst_x, layout.dst_y))
    })
}

/// Single host-framebuffer lock (also owns the compositor cursor state). Every access to the
/// Limine framebuffer (`with_host_fb`, `with_host_fb_raw`, `set_cursor`) acquires this mutex
/// before constructing `&mut [u8]`, serializing concurrent CPUs and preventing aliasing UB
/// (card 47.1). Never acquired from IRQ context.
static CURSOR: spin::Mutex<CursorOverlay> = spin::Mutex::new(CursorOverlay::new());

/// GOP text console state (RAM cell grid + line-boundary domain tracking) serialized under
/// `CURSOR -> EARLY_CONSOLE`.
struct FbConsoleState {
    con: EarlyFbConsole,
    last_dom: u32,
    line_start: bool,
}

impl FbConsoleState {
    const fn new() -> Self {
        Self {
            con: EarlyFbConsole::new(),
            last_dom: 0,
            line_start: true,
        }
    }
}

/// Early-boot and `dom0>` GOP text console state; active whenever no graphical guest or
/// compositor view owns the framebuffer.
static EARLY_CONSOLE: spin::Mutex<FbConsoleState> = spin::Mutex::new(FbConsoleState::new());
static EARLY_LOG_ENABLED: AtomicBool = AtomicBool::new(true);
/// True while a graphical guest (`virtio-gpu` scanout / `fbterm`), focused tab, or compositor
/// modal owns the display below `BAR_H`.
static GRAPHICS_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Set whenever graphics take over so returning to `dom0>` repaints the GOP console cleanly.
static CONSOLE_NEEDS_REPAINT: AtomicBool = AtomicBool::new(false);

/// One-shot claim preventing concurrent panicking CPUs from aliasing the framebuffer.
static PANIC_FB_CLAIMED: AtomicBool = AtomicBool::new(false);

/// Allocation-free fixed-capacity formatter buffer for early GOP logs and panics.
struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("<utf8-err>")
    }
}

impl<const N: usize> fmt::Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let take = bytes.len().min(avail);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

/// Stop mirroring early kernel boot lines to the GOP framebuffer.
#[allow(dead_code)]
pub fn disable_early_log() {
    EARLY_LOG_ENABLED.store(false, Ordering::Release);
}

/// True when the GOP text console owns the display (no graphical guest or focused tab active).
#[inline]
pub fn console_active() -> bool {
    !GRAPHICS_ACTIVE.load(Ordering::Acquire)
        && crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed) == hv_abi::FOCUS_NONE
}

/// Hand display ownership below `BAR_H` to a graphical guest (`virtio-gpu` / `fbterm`) or
/// compositor modal. Lock-free and safe on hot scanout blit paths.
#[inline]
pub fn yield_to_graphics() {
    GRAPHICS_ACTIVE.store(true, Ordering::Release);
    CONSOLE_NEEDS_REPAINT.store(true, Ordering::Release);
}

/// Return display ownership to the GOP text console once no graphical guest owns the screen;
/// the next console write repaints cleanly over any stale desktop pixels.
#[inline]
pub fn release_graphics() {
    GRAPHICS_ACTIVE.store(false, Ordering::Release);
}

/// Mirror `Hc::ConsoleWrite` bytes onto the GOP text console whenever no graphical guest owns
/// the screen. `dom0` (`privileged == true`) prints cleanly without the serial `[hc] (d1) `
/// prefix; unprivileged domU output is tagged `[d<id>] `.
pub fn console_write(dom_id: u32, privileged: bool, bytes: &[u8]) {
    if bytes.is_empty() || !console_active() {
        return;
    }
    with_host_fb(|opt| {
        let Some(fb) = opt else { return };
        let mut st = EARLY_CONSOLE.lock();
        if CONSOLE_NEEDS_REPAINT.swap(false, Ordering::AcqRel) {
            st.con.invalidate();
        }
        let fg = if privileged { 0x00F8_FAFC } else { 0x0093_C5FD };
        if privileged {
            if st.last_dom != 0 && st.last_dom != dom_id && !st.line_start {
                st.con.write_bytes(fb, b"\n", fg);
            }
            st.con.write_bytes(fb, bytes, fg);
            st.last_dom = dom_id;
            st.line_start = bytes.last() == Some(&b'\n');
        } else {
            for chunk in bytes.split_inclusive(|&b| b == b'\n') {
                let switched = st.last_dom != 0 && st.last_dom != dom_id;
                if switched && !st.line_start {
                    st.con.write_bytes(fb, b"\n", fg);
                    st.line_start = true;
                }
                if st.line_start || switched {
                    let mut tag = StackBuf::<24>::new();
                    let _ = write!(tag, "[d{}] ", dom_id);
                    st.con.write_bytes(fb, tag.as_str().as_bytes(), fg);
                }
                st.con.write_bytes(fb, chunk, fg);
                st.last_dom = dom_id;
                st.line_start = chunk.last() == Some(&b'\n');
            }
        }
    });
}

/// Mirror a concise early-boot diagnostic line onto the Limine GOP framebuffer (no-op once
/// a graphical guest takes over or when no 32-bpp framebuffer is present).
pub fn early_log_args(args: fmt::Arguments<'_>) {
    early_log_colored(args, 0x00E2_E8F0);
}

/// Like [`early_log_args`], rendered in warning amber on the GOP console.
pub fn early_log_warn(args: fmt::Arguments<'_>) {
    early_log_colored(args, 0x00FA_CC15);
}

fn early_log_colored(args: fmt::Arguments<'_>, fg: u32) {
    if !EARLY_LOG_ENABLED.load(Ordering::Acquire) || !console_active() {
        return;
    }
    let mut line = StackBuf::<256>::new();
    let _ = line.write_fmt(args);
    with_host_fb(|opt| {
        if let Some(fb) = opt {
            let mut st = EARLY_CONSOLE.lock();
            if CONSOLE_NEEDS_REPAINT.swap(false, Ordering::AcqRel) {
                st.con.invalidate();
            }
            st.con.write_line(fb, line.as_str(), fg);
            st.last_dom = 0;
            st.line_start = true;
        }
    });
}

/// Render a high-contrast `#![no_std]` allocation-free panic banner directly onto the Limine GOP
/// framebuffer. Returns `Some((width, height, painted_pixels))` when a 32-bpp GOP framebuffer
/// was available and painted.
///
/// Safe even if the panic originated while holding `CURSOR`: uses a one-shot atomic claim
/// (`PANIC_FB_CLAIMED`) instead of blocking on `CURSOR.lock()`.
pub fn panic_render(info: &core::panic::PanicInfo<'_>) -> Option<(u32, u32, u32)> {
    if PANIC_FB_CLAIMED.swap(true, Ordering::AcqRel) {
        return None;
    }
    let fb = crate::boot::FRAMEBUFFER
        .response()
        .and_then(|r| r.framebuffers().first().copied())
        .filter(|fb| fb.bpp == 32)?;
    // Try acquiring CURSOR cleanly if uncontended; if already held (re-entrant panic inside fb),
    // proceed directly because the hypervisor is halting in panic and `PANIC_FB_CLAIMED` ensures
    // single-CPU ownership of this emergency view.
    let _guard = CURSOR.try_lock();
    // SAFETY: Limine maps the 32-bpp GOP framebuffer in HHDM for the kernel's lifetime.
    // `PANIC_FB_CLAIMED` guarantees at most one CPU ever executes this emergency panic render,
    // and the kernel halts immediately after panic output completes.
    let pixels = unsafe { fb.as_slice_mut() };
    let (raw_w, raw_h, pitch) =
        virtio_modern::gpu2d::sanitize_host_fb(pixels.len(), fb.width, fb.height, fb.pitch)?;
    let ew = EFF_W.load(Ordering::Acquire);
    let eh = EFF_H.load(Ordering::Acquire);
    let (w, h) = if ew > 0 && eh > 0 {
        (raw_w.min(ew), raw_h.min(eh))
    } else {
        (raw_w, raw_h)
    };
    let mut host = HostFb::new(pixels, w, h, pitch);
    host.scale = FB_SCALE.load(Ordering::Acquire).max(1);
    host.dst_x = FB_DST_X.load(Ordering::Acquire);
    host.dst_y = FB_DST_Y.load(Ordering::Acquire);

    let mut loc_buf = StackBuf::<192>::new();
    let loc_str = info.location().map(|loc| {
        let _ = write!(
            loc_buf,
            "Location: {}:{}:{}",
            loc.file(),
            loc.line(),
            loc.column()
        );
        loc_buf.as_str()
    });
    let mut msg_buf = StackBuf::<512>::new();
    let _ = write!(msg_buf, "{}", info.message());
    let written = virtio_modern::gpu2d::render_panic_banner(
        &mut host,
        "=== HVOS KERNEL PANIC ===",
        loc_str,
        msg_buf.as_str(),
        "System halted. Serial COM1 + flight recorder dumped if attached.",
    );
    Some((w, h, written))
}

fn with_locked_fb<R>(f: impl FnOnce(Option<(&mut CursorOverlay, &mut HostFb)>) -> R) -> R {
    let mut c = CURSOR.lock();
    let fb = crate::boot::FRAMEBUFFER
        .response()
        .and_then(|r| r.framebuffers().first().copied())
        .filter(|fb| fb.bpp == 32);
    let Some(fb) = fb else {
        return f(None);
    };
    // SAFETY: Limine maps the framebuffer (`address`, `pitch * height` bytes) in the HHDM for
    // the kernel's lifetime. `CURSOR` is held across the entire lifetime of `pixels` and every
    // framebuffer accessor in the kernel goes through `with_locked_fb`, so this is the only
    // live mutable view across all CPUs.
    let pixels = unsafe { fb.as_slice_mut() };
    // Card 44.2: hardened UEFI GOP handoff. Validate the reported width/height/pitch and clamp
    // the height to the bytes actually mapped so an out-of-range firmware mode can never make
    // the compositor paint outside the framebuffer.
    let Some((raw_w, raw_h, pitch)) =
        virtio_modern::gpu2d::sanitize_host_fb(pixels.len(), fb.width, fb.height, fb.pitch)
    else {
        return f(None);
    };
    let ew = EFF_W.load(Ordering::Acquire);
    let eh = EFF_H.load(Ordering::Acquire);
    let (w, h) = if ew > 0 && eh > 0 {
        (raw_w.min(ew), raw_h.min(eh))
    } else {
        (raw_w, raw_h)
    };
    let sp = SHADOW_PTR.load(Ordering::Acquire);
    let sl = SHADOW_LEN.load(Ordering::Acquire) as usize;
    let shadow = if sp != 0 && sl >= (w as usize) * (h as usize) * 4 {
        // SAFETY: `SHADOW_PTR` is a boot-allocated contiguous RAM buffer exclusively accessed
        // while `CURSOR` mutex is held (same lifetime/exclusivity as `pixels`).
        Some(unsafe { core::slice::from_raw_parts_mut(sp as *mut u8, sl) })
    } else {
        None
    };
    let mut host = HostFb {
        pixels,
        shadow,
        width: w,
        height: h,
        pitch,
        write_only_vram: true,
        scale: FB_SCALE.load(Ordering::Acquire).max(1),
        dst_x: FB_DST_X.load(Ordering::Acquire),
        dst_y: FB_DST_Y.load(Ordering::Acquire),
    };
    f(Some((&mut *c, &mut host)))
}

/// Like [`with_host_fb_raw`], but the cursor sprite is lifted (backing restored) before `f` and
/// painted again afterwards, so blits/bar redraws never destroy or capture sprite pixels.
pub fn with_host_fb<R>(f: impl FnOnce(Option<&mut HostFb>) -> R) -> R {
    with_locked_fb(|opt| match opt {
        Some((c, fb)) => {
            c.lift(fb);
            let r = f(Some(fb));
            c.compose(fb);
            r
        }
        None => f(None),
    })
}

/// Move the cursor to `(x, y)` (`Some`) or hide it (`None`). `false` without a host fb.
pub fn set_cursor(pos: Option<(i32, i32)>) -> bool {
    with_locked_fb(|opt| {
        let Some((c, fb)) = opt else { return false };
        match pos {
            Some((x, y)) => c.move_to(fb, x, y),
            None => c.hide(fb),
        }
        true
    })
}

/// Run `f` with the first Limine framebuffer if it is 32 bpp; `None` is passed when the
/// bootloader provided no usable framebuffer (flushes are then only counted/checksummed).
pub fn with_host_fb_raw<R>(f: impl FnOnce(Option<&mut HostFb>) -> R) -> R {
    with_locked_fb(|opt| f(opt.map(|(_, fb)| fb)))
}
