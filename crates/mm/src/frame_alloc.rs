//! Bitmap-backed physical-frame allocator.
//!
//! A frame is a 4 KiB physical page. The allocator owns a bitmap (one bit per
//! frame) that it borrows mutably: bit `i` set means frame `i` is allocated,
//! clear means free. Frames are addressed by physical address; frame `i`
//! covers `[base + i*PAGE, base + (i+1)*PAGE)`.
//!
//! The bitmap is initialized with every bit set (all frames allocated), so a
//! freshly created allocator hands out nothing until ranges are added via
//! [`BitmapFrameAllocator::add_free_range`].

/// Size of a frame in bytes (4 KiB).
const PAGE: u64 = 4096;

/// Errors returned by [`BitmapFrameAllocator::free`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreeError {
    /// The frame is not currently allocated (double free).
    NotAllocated,
    /// The address is not frame-aligned.
    Unaligned,
    /// The address is outside the allocator's range.
    OutOfRange,
}

/// A bitmap-backed physical-frame allocator.
///
/// Borrows the backing bitmap mutably for its lifetime.
pub struct BitmapFrameAllocator<'a> {
    bitmap: &'a mut [u64],
    base: u64,
    total_frames: u64,
    free_count: u64,
}

impl<'a> BitmapFrameAllocator<'a> {
    /// Number of 64-bit words needed to hold `frames` bits.
    pub fn bitmap_words_needed(frames: u64) -> usize {
        ((frames + 63) / 64) as usize
    }

    /// Create an allocator over `bitmap` covering `total_frames` frames at
    /// physical base `base`.
    ///
    /// All frames start allocated (nothing is free). `bitmap` must have at
    /// least [`Self::bitmap_words_needed`](`total_frames`) words; this panics
    /// otherwise.
    pub fn new(bitmap: &'a mut [u64], base: u64, total_frames: u64) -> Self {
        let needed = Self::bitmap_words_needed(total_frames);
        assert!(
            bitmap.len() >= needed,
            "bitmap has {} words, need {} for {total_frames} frames",
            bitmap.len(),
            needed
        );
        // Start with every frame allocated (all bits set), including any tail
        // bits beyond `total_frames` so they are never handed out.
        for word in bitmap.iter_mut() {
            *word = u64::MAX;
        }
        Self {
            bitmap: &mut bitmap[..needed],
            base,
            total_frames,
            free_count: 0,
        }
    }

    /// Total number of frames this allocator manages.
    pub fn total_frames(&self) -> u64 {
        self.total_frames
    }

    /// Number of frames currently free.
    pub fn free_frames(&self) -> u64 {
        self.free_count
    }

    /// Allocate one free frame, returning its physical address, or `None` if
    /// none are free. Frames are handed out in ascending order.
    pub fn alloc(&mut self) -> Option<u64> {
        for i in 0..self.total_frames {
            if !self.is_allocated(i) {
                self.set_allocated(i, true);
                self.free_count -= 1;
                return Some(self.base + i * PAGE);
            }
        }
        None
    }

    /// Free a previously allocated frame.
    pub fn free(&mut self, addr: u64) -> Result<(), FreeError> {
        if addr % PAGE != 0 {
            return Err(FreeError::Unaligned);
        }
        let end = self.base + self.total_frames * PAGE;
        if addr < self.base || addr >= end {
            return Err(FreeError::OutOfRange);
        }
        let i = (addr - self.base) / PAGE;
        if !self.is_allocated(i) {
            return Err(FreeError::NotAllocated);
        }
        self.set_allocated(i, false);
        self.free_count += 1;
        Ok(())
    }

    /// Allocate a run of `frames` physically contiguous free frames whose start
    /// address is a multiple of `align_frames * PAGE`.
    ///
    /// Lowest-address first fit. Returns `None` if `frames == 0`,
    /// `align_frames == 0`, `frames > total_frames`, or no such run exists.
    /// On success all `frames` frames are marked allocated and the free count
    /// is decremented; on failure nothing changes. Never hands out frames
    /// beyond the tracked count (tail bits).
    pub fn alloc_contiguous(&mut self, frames: u64, align_frames: u64) -> Option<u64> {
        if frames == 0 || align_frames == 0 || frames > self.total_frames {
            return None;
        }
        let align_bytes = align_frames * PAGE;
        let mut start = 0u64;
        while start + frames <= self.total_frames {
            if (self.base + start * PAGE) % align_bytes == 0 {
                let mut all_free = true;
                for i in start..start + frames {
                    if self.is_allocated(i) {
                        all_free = false;
                        break;
                    }
                }
                if all_free {
                    for i in start..start + frames {
                        self.set_allocated(i, true);
                    }
                    self.free_count -= frames;
                    return Some(self.base + start * PAGE);
                }
            }
            start += 1;
        }
        None
    }

    /// Free a run of `frames` contiguous frames starting at `addr`.
    ///
    /// Validates everything first — `Unaligned`, then `OutOfRange` for the
    /// whole run, then `NotAllocated` if any frame in the run is not
    /// allocated — and only if all checks pass frees every frame. On any error
    /// nothing changes (atomic).
    pub fn free_contiguous(&mut self, addr: u64, frames: u64) -> Result<(), FreeError> {
        if addr % PAGE != 0 {
            return Err(FreeError::Unaligned);
        }
        let end = self.base + self.total_frames * PAGE;
        if addr < self.base {
            return Err(FreeError::OutOfRange);
        }
        let run_end = addr
            .checked_add(frames * PAGE)
            .ok_or(FreeError::OutOfRange)?;
        if run_end > end {
            return Err(FreeError::OutOfRange);
        }
        let first_frame = (addr - self.base) / PAGE;
        for i in first_frame..first_frame + frames {
            if !self.is_allocated(i) {
                return Err(FreeError::NotAllocated);
            }
        }
        for i in first_frame..first_frame + frames {
            self.set_allocated(i, false);
        }
        self.free_count += frames;
        Ok(())
    }

    /// Mark the frames that lie *fully* inside `[start, end)` as free.
    ///
    /// Rounding is inward: a frame is only freed if it is entirely within the
    /// range. Frames already free are left unchanged (idempotent).
    pub fn add_free_range(&mut self, start: u64, end: u64) {
        if end <= start {
            return;
        }
        let start_off = start.saturating_sub(self.base);
        let end_off = end.saturating_sub(self.base);
        if end_off == 0 {
            return;
        }
        let first = (start_off + PAGE - 1) / PAGE;
        let last = end_off / PAGE - 1;
        let first = first.min(self.total_frames);
        let last = last.min(self.total_frames - 1);
        if first > last {
            return;
        }
        for i in first..=last {
            if self.is_allocated(i) {
                self.set_allocated(i, false);
                self.free_count += 1;
            }
        }
    }

    /// Mark every frame *touched* by `[start, end)` as allocated.
    ///
    /// Rounding is outward: a frame is reserved if the range overlaps it at
    /// all. Frames already allocated are left unchanged (idempotent).
    pub fn reserve_range(&mut self, start: u64, end: u64) {
        if end <= start {
            return;
        }
        if end <= self.base {
            return;
        }
        let first = start.saturating_sub(self.base) / PAGE;
        let last = (end - 1).saturating_sub(self.base) / PAGE;
        let first = first.min(self.total_frames - 1);
        let last = last.min(self.total_frames - 1);
        if first > last {
            return;
        }
        for i in first..=last {
            if !self.is_allocated(i) {
                self.set_allocated(i, true);
                self.free_count -= 1;
            }
        }
    }

    /// Whether frame `i` is currently allocated.
    fn is_allocated(&self, i: u64) -> bool {
        let word = (i / 64) as usize;
        let bit = (i % 64) as u32;
        (self.bitmap[word] >> bit) & 1 == 1
    }

    /// Set or clear the allocated bit for frame `i`.
    fn set_allocated(&mut self, i: u64, allocated: bool) {
        let word = (i / 64) as usize;
        let bit = (i % 64) as u32;
        if allocated {
            self.bitmap[word] |= 1u64 << bit;
        } else {
            self.bitmap[word] &= !(1u64 << bit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn alloc_is_aligned_and_exhausts() {
        let mut bm = vec![0u64; BitmapFrameAllocator::bitmap_words_needed(8)];
        let mut a = BitmapFrameAllocator::new(&mut bm, 0, 8);
        a.add_free_range(0, 0x20000);
        assert_eq!(a.free_frames(), 8);
        for _ in 0..8 {
            let x = a.alloc().unwrap();
            assert_eq!(x % PAGE, 0);
        }
        assert_eq!(a.alloc(), None);
        assert_eq!(a.free_frames(), 0);
    }

    #[test]
    fn free_reuses_and_counts() {
        let mut bm = vec![0u64; BitmapFrameAllocator::bitmap_words_needed(4)];
        let mut a = BitmapFrameAllocator::new(&mut bm, 0, 4);
        a.add_free_range(0, 0x10000);
        let x = a.alloc().unwrap();
        assert_eq!(a.free_frames(), 3);
        assert_eq!(a.free(x), Ok(()));
        assert_eq!(a.free_frames(), 4);
        assert_eq!(a.free(x), Err(FreeError::NotAllocated));
    }

    #[test]
    fn words_needed_rounds_up() {
        assert_eq!(BitmapFrameAllocator::bitmap_words_needed(0), 0);
        assert_eq!(BitmapFrameAllocator::bitmap_words_needed(64), 1);
        assert_eq!(BitmapFrameAllocator::bitmap_words_needed(65), 2);
    }
}
