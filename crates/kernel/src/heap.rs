//! Kernel heap: a `linked_list_allocator::LockedHeap` backed by the region
//! reserved by `memory::init`.

use linked_list_allocator::LockedHeap;

/// The global allocator. Empty until [`init`] is called.
#[global_allocator]
static ALLOC: LockedHeap = LockedHeap::empty();

/// Initialize the global allocator with the heap region.
///
/// # Safety
///
/// `heap_virt` must be a valid virtual address, and the memory in
/// `[heap_virt, heap_virt + size)` must not be used for anything else. This
/// must be called at most once, before any allocation.
pub unsafe fn init(heap_virt: usize, size: usize) {
    unsafe {
        ALLOC.lock().init(heap_virt as *mut u8, size);
    }
}
