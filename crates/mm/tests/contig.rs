use mm::frame_alloc::{BitmapFrameAllocator, FreeError};

const PAGE: u64 = 4096;

fn bm(frames: u64) -> Vec<u64> {
    vec![0u64; BitmapFrameAllocator::bitmap_words_needed(frames)]
}

#[test]
fn contiguous_basic() {
    let mut b = bm(128);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 128);
    a.add_free_range(0, 128 * PAGE);
    let x = a.alloc_contiguous(3, 1).unwrap();
    assert_eq!(x, 0);
    assert_eq!(a.free_frames(), 125);
    for _ in 0..125 {
        let y = a.alloc().unwrap();
        assert!(y < x || y >= x + 3 * PAGE);
    }
    assert_eq!(a.alloc(), None);
}

#[test]
fn contiguous_alignment() {
    let mut b = bm(128);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 128);
    a.add_free_range(PAGE, 128 * PAGE);
    assert_eq!(a.alloc_contiguous(4, 4), Some(4 * PAGE));
    assert_eq!(a.alloc_contiguous(2, 8), Some(8 * PAGE));
}

#[test]
fn contiguous_first_fit_in_fragmented_space() {
    let mut b = bm(128);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 128);
    a.add_free_range(0, PAGE);
    a.add_free_range(2 * PAGE, 3 * PAGE);
    a.add_free_range(4 * PAGE, 7 * PAGE);
    assert_eq!(a.free_frames(), 5);
    assert_eq!(a.alloc_contiguous(3, 1), Some(4 * PAGE));
    assert_eq!(a.alloc_contiguous(2, 1), None);
    assert_eq!(a.free_frames(), 2);
}

#[test]
fn contiguous_failure_changes_nothing() {
    let mut b = bm(128);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 128);
    a.add_free_range(0, 5 * PAGE);
    assert_eq!(a.alloc_contiguous(10, 1), None);
    assert_eq!(a.free_frames(), 5);
}

#[test]
fn contiguous_zero_args() {
    let mut b = bm(128);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 128);
    a.add_free_range(0, 128 * PAGE);
    assert_eq!(a.alloc_contiguous(0, 1), None);
    assert_eq!(a.alloc_contiguous(2, 0), None);
    assert_eq!(a.free_frames(), 128);
}

#[test]
fn contiguous_crosses_word_boundary() {
    let mut b = bm(128);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 128);
    a.add_free_range(60 * PAGE, 70 * PAGE);
    assert_eq!(a.alloc_contiguous(10, 1), Some(60 * PAGE));
    assert_eq!(a.free_frames(), 0);
}

#[test]
fn contiguous_tail_bits_never_used() {
    let mut b = bm(65);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 65);
    a.add_free_range(0, 1 << 32);
    assert_eq!(a.alloc_contiguous(66, 1), None);
    assert_eq!(a.alloc_contiguous(65, 1), Some(0));
    assert_eq!(a.free_frames(), 0);
}

#[test]
fn free_contiguous_roundtrip_and_errors() {
    let mut b = bm(128);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 128);
    a.add_free_range(0, 128 * PAGE);
    let x = a.alloc_contiguous(4, 1).unwrap();
    assert_eq!(a.free_frames(), 124);
    assert_eq!(a.free_contiguous(x, 4), Ok(()));
    assert_eq!(a.free_frames(), 128);
    assert_eq!(a.free_contiguous(x, 4), Err(FreeError::NotAllocated));
    assert_eq!(a.free_frames(), 128);
    assert_eq!(a.free_contiguous(x + 1, 1), Err(FreeError::Unaligned));
    assert_eq!(a.free_contiguous(200 * PAGE, 1), Err(FreeError::OutOfRange));
    assert_eq!(a.free_contiguous(126 * PAGE, 4), Err(FreeError::OutOfRange));
}

#[test]
fn free_contiguous_is_atomic() {
    let mut b = bm(128);
    let mut a = BitmapFrameAllocator::new(&mut b, 0, 128);
    a.add_free_range(0, 128 * PAGE);
    let x = a.alloc_contiguous(4, 1).unwrap();
    assert_eq!(a.free(x + PAGE), Ok(()));
    let before = a.free_frames();
    assert_eq!(a.free_contiguous(x, 4), Err(FreeError::NotAllocated));
    assert_eq!(a.free_frames(), before);
}
