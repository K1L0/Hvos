//! Physical memory manager: bitmap-backed frame allocator + kernel heap region.
//!
//! The frame allocator is backed by a `static mut` bitmap (one bit per 4 KiB
//! frame, covering 32 GiB of physical address space). The kernel heap region
//! is carved out of the largest USABLE memory-map entry and reserved in the
//! frame allocator so it is never handed out as a frame.

use limine::memmap;
use mm::frame_alloc::BitmapFrameAllocator;

use crate::smp::IrqSpinLock;

/// Covers 32 GiB of physical address space (8 Mi frames * 4 KiB).
const MAX_FRAMES: u64 = 8 * 1024 * 1024;

/// One bit per frame: MAX_FRAMES / 64 = 131072 words (~1 MiB of .bss).
static mut FRAME_BITMAP: [u64; 131072] = [0; 131072];

/// The frame allocator, initialized once by [`init`].
pub static FRAMES: IrqSpinLock<Option<BitmapFrameAllocator<'static>>> = IrqSpinLock::new(None);

/// Initialize the frame allocator from the Limine memory map.
///
/// Adds every USABLE region as free, reserves the low 1 MiB, picks the heap
/// region (largest USABLE entry with base >= 0x10_0000), and reserves it.
///
/// Returns `(heap_virt, heap_size)` where `heap_virt = hhdm + heap_phys`.
pub fn init(hhdm: u64, entries: &[&memmap::Entry]) -> (u64, u64) {
    // Get a 'static mutable slice of the bitmap.
    let bitmap: &'static mut [u64] = unsafe {
        // SAFETY: `FRAME_BITMAP` is a `static mut` array. This is the only
        // place that takes a reference to it, and it happens exactly once
        // during single-threaded boot (before any other code runs). The
        // resulting reference is stored in `FRAMES`, the sole owner for the
        // rest of boot. No aliasing is possible.
        &mut *(&raw mut FRAME_BITMAP)
    };

    let mut alloc = BitmapFrameAllocator::new(bitmap, 0, MAX_FRAMES);

    // Add every USABLE region as free.
    for entry in entries {
        if entry.type_ == memmap::MEMMAP_USABLE {
            alloc.add_free_range(entry.base, entry.base + entry.length);
        }
    }

    // Never hand out the low 1 MiB.
    alloc.reserve_range(0, 0x10_0000);

    // Pick the heap region: the largest USABLE entry with base >= 0x10_0000.
    let mut best: Option<&memmap::Entry> = None;
    for entry in entries {
        if entry.type_ == memmap::MEMMAP_USABLE && entry.base >= 0x10_0000 {
            match best {
                Some(b) if b.length >= entry.length => {}
                _ => best = Some(entry),
            }
        }
    }
    let heap_entry = match best {
        Some(e) => e,
        None => panic!("no USABLE region >= 0x10_0000 for the kernel heap"),
    };

    // heap_phys = base aligned up to 4096; heap_size = min(16 MiB, length/2).
    let heap_phys = (heap_entry.base + 4095) & !4095;
    let heap_size = (16 * 1024 * 1024).min(heap_entry.length / 2);
    alloc.reserve_range(heap_phys, heap_phys + heap_size);

    // Store the allocator.
    *FRAMES.lock() = Some(alloc);

    (hhdm + heap_phys, heap_size)
}
