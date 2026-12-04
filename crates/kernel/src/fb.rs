//! Host (Limine) framebuffer access for the virtio-gpu scanout blit.

use virtio_modern::gpu2d::HostFb;

/// Run `f` with the first Limine framebuffer if it is 32 bpp; `None` is passed when the
/// bootloader provided no usable framebuffer (flushes are then only counted/checksummed).
pub fn with_host_fb<R>(f: impl FnOnce(Option<&mut HostFb>) -> R) -> R {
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
