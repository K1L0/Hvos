//! Host (Limine) framebuffer access for the virtio-gpu scanout blit.

use virtio_modern::gpu2d::{CursorOverlay, HostFb};

/// Single host-framebuffer lock (also owns the compositor cursor state). Every access to the
/// Limine framebuffer (`with_host_fb`, `with_host_fb_raw`, `set_cursor`) acquires this mutex
/// before constructing `&mut [u8]`, serializing concurrent CPUs and preventing aliasing UB
/// (card 47.1). Never acquired from IRQ context.
static CURSOR: spin::Mutex<CursorOverlay> = spin::Mutex::new(CursorOverlay::new());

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
