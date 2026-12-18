//! Host (Limine) framebuffer access for the virtio-gpu scanout blit, early boot GOP console,
//! and lock-free bare-metal panic banner rendering (Batch 51).

use core::fmt::{self, Write as _};
use core::sync::atomic::{AtomicBool, Ordering};

use virtio_modern::gpu2d::{CursorOverlay, EarlyFbConsole, HostFb};

/// Single host-framebuffer lock (also owns the compositor cursor state). Every access to the
/// Limine framebuffer (`with_host_fb`, `with_host_fb_raw`, `set_cursor`) acquires this mutex
/// before constructing `&mut [u8]`, serializing concurrent CPUs and preventing aliasing UB
/// (card 47.1). Never acquired from IRQ context.
static CURSOR: spin::Mutex<CursorOverlay> = spin::Mutex::new(CursorOverlay::new());

/// Early-boot GOP text console state; mirrored until `disable_early_log()` before `dom0` starts.
static EARLY_CONSOLE: spin::Mutex<EarlyFbConsole> = spin::Mutex::new(EarlyFbConsole::new());
static EARLY_LOG_ENABLED: AtomicBool = AtomicBool::new(true);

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

/// Stop mirroring early kernel boot lines to the GOP framebuffer (called before `dom0` launches
/// so the desktop compositor owns the display cleanly).
pub fn disable_early_log() {
    EARLY_LOG_ENABLED.store(false, Ordering::Release);
}

/// Mirror a concise early-boot diagnostic line onto the Limine GOP framebuffer (no-op once
/// `dom0` takes over or when no 32-bpp framebuffer is present).
pub fn early_log_args(args: fmt::Arguments<'_>) {
    early_log_colored(args, 0x00E2_E8F0);
}

/// Like [`early_log_args`], rendered in warning amber on the GOP console.
pub fn early_log_warn(args: fmt::Arguments<'_>) {
    early_log_colored(args, 0x00FA_CC15);
}

fn early_log_colored(args: fmt::Arguments<'_>, fg: u32) {
    if !EARLY_LOG_ENABLED.load(Ordering::Acquire) {
        return;
    }
    let mut line = StackBuf::<256>::new();
    let _ = line.write_fmt(args);
    with_host_fb_raw(|opt| {
        if let Some(fb) = opt {
            let mut con = EARLY_CONSOLE.lock();
            con.write_line(fb, line.as_str(), fg);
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
    let (w, h, pitch) =
        virtio_modern::gpu2d::sanitize_host_fb(pixels.len(), fb.width, fb.height, fb.pitch)?;
    let mut host = HostFb {
        pixels,
        width: w,
        height: h,
        pitch,
    };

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
    let Some((w, h, pitch)) =
        virtio_modern::gpu2d::sanitize_host_fb(pixels.len(), fb.width, fb.height, fb.pitch)
    else {
        return f(None);
    };
    let mut host = HostFb {
        pixels,
        width: w,
        height: h,
        pitch,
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
