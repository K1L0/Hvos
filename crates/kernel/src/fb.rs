//! Host (Limine) framebuffer access for the virtio-gpu scanout blit.

use virtio_modern::gpu2d::{CursorOverlay, HostFb};

/// The compositor cursor. Always lifted from the framebuffer around other users of it.
static CURSOR: spin::Mutex<CursorOverlay> = spin::Mutex::new(CursorOverlay::new());

/// Like [`with_host_fb_raw`], but the cursor sprite is lifted (backing restored) before `f` and
/// painted again afterwards, so blits/bar redraws never destroy or capture sprite pixels.
pub fn with_host_fb<R>(f: impl FnOnce(Option<&mut HostFb>) -> R) -> R {
    with_host_fb_raw(|fb| match fb {
        Some(fb) => {
            let mut c = CURSOR.lock();
            c.lift(fb);
            let r = f(Some(&mut *fb));
            c.compose(fb);
            r
        }
        None => f(None),
    })
}

/// Move the cursor to `(x, y)` (`Some`) or hide it (`None`). `false` without a host fb.
pub fn set_cursor(pos: Option<(i32, i32)>) -> bool {
    with_host_fb_raw(|fb| {
        let Some(fb) = fb else { return false };
        let mut c = CURSOR.lock();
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
    let fb = crate::boot::FRAMEBUFFER
        .response()
        .and_then(|r| r.framebuffers().first().copied())
        .filter(|fb| fb.bpp == 32 && fb.width <= u32::MAX as u64 && fb.pitch <= u32::MAX as u64);
    let Some(fb) = fb else {
        return f(None);
    };
    // SAFETY: Limine maps the framebuffer (`address`, `pitch * height` bytes) in the HHDM for
    // the kernel's lifetime; the hypervisor is single-CPU and nothing else writes through it
    // while a flush runs, so this is the only live mutable view.
    let pixels = unsafe { fb.as_slice_mut() };
    let mut host = HostFb {
        pixels,
        width: fb.width as u32,
        height: fb.height as u32,
        pitch: fb.pitch as u32,
    };
    f(Some(&mut host))
}
