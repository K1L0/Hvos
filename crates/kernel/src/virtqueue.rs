//! Split virtqueue (legacy and VirtIO 1.0 modern vring) adapter backed by
//! [`virtio_modern::vring::SplitVirtqueue`].
//!
//! All descriptor parsing, cycle detection, and bounds/overflow checks live in the
//! host-tested `virtio-modern::vring` module (Batch 48B).

use crate::virtio::GuestRam;

pub use virtio_modern::vring::{DescChain, QUEUE_SIZE, Segment, SplitVirtqueue, VringMem};

impl VringMem for GuestRam<'_> {
    fn contains(&self, gpa: u64, len: u64) -> bool {
        GuestRam::contains(self, gpa, len)
    }

    fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()> {
        GuestRam::read(self, gpa, out)
    }

    fn write(&self, gpa: u64, data: &[u8]) -> Option<()> {
        GuestRam::write(self, gpa, data)
    }
}
