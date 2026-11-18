use mm::frame_alloc::{BitmapFrameAllocator, FreeError};

const PAGE: u64 = 4096;

fn bitmap(frames: u64) -> Vec<u64> {
    vec![0u64; BitmapFrameAllocator::bitmap_words_needed(frames)]
}

#[test]
fn words_needed() {
    assert_eq!(BitmapFrameAllocator::bitmap_words_needed(0), 0);
    assert_eq!(BitmapFrameAllocator::bitmap_words_needed(1), 1);
    assert_eq!(BitmapFrameAllocator::bitmap_words_needed(64), 1);
    assert_eq!(BitmapFrameAllocator::bitmap_words_needed(65), 2);
    assert_eq!(BitmapFrameAllocator::bitmap_words_needed(128), 2);
}

#[test]
fn new_is_all_used() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    assert_eq!(a.total_frames(), 64);
    assert_eq!(a.free_frames(), 0);
    assert_eq!(a.alloc(), None);
}

#[test]
#[should_panic]
fn new_panics_when_bitmap_too_small() {
    let mut bm: Vec<u64> = vec![];
    let _ = BitmapFrameAllocator::new(&mut bm, 0, 64);
}

#[test]
fn alloc_until_exhausted() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    a.add_free_range(0x1000, 0x5000);
    assert_eq!(a.free_frames(), 4);
    let mut got = Vec::new();
    for _ in 0..100 {
        match a.alloc() {
            Some(x) => got.push(x),
            None => break,
        }
    }
    got.sort();
    assert_eq!(got, vec![0x1000, 0x2000, 0x3000, 0x4000]);
    assert_eq!(a.free_frames(), 0);
    assert_eq!(a.alloc(), None);
}

#[test]
fn free_and_reuse() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    a.add_free_range(0x1000, 0x5000);
    let x = a.alloc().unwrap();
    assert_eq!(a.free_frames(), 3);
    assert_eq!(a.free(x), Ok(()));
    assert_eq!(a.free_frames(), 4);
    assert!(a.alloc().is_some());
}

#[test]
fn free_errors() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    a.add_free_range(0x1000, 0x5000);
    let x = a.alloc().unwrap();
    assert_eq!(a.free(x), Ok(()));
    assert_eq!(a.free(x), Err(FreeError::NotAllocated));
    assert_eq!(a.free(0x1001), Err(FreeError::Unaligned));
    assert_eq!(a.free(0x40000), Err(FreeError::OutOfRange));
    assert_eq!(a.free(0x1_0000_0000), Err(FreeError::OutOfRange));
}

#[test]
fn add_free_range_rounds_inward() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    // only frames 0x2000 and 0x3000 lie fully inside [0x1800, 0x4800)
    a.add_free_range(0x1800, 0x4800);
    assert_eq!(a.free_frames(), 2);
}

#[test]
fn reserve_range_rounds_outward() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    a.add_free_range(0x1000, 0x6000);
    assert_eq!(a.free_frames(), 5);
    // touches frames 0x2000 and 0x3000
    a.reserve_range(0x2000, 0x3001);
    assert_eq!(a.free_frames(), 3);
    let mut got = Vec::new();
    for _ in 0..100 {
        match a.alloc() {
            Some(x) => got.push(x),
            None => break,
        }
    }
    got.sort();
    assert_eq!(got, vec![0x1000, 0x4000, 0x5000]);
}

#[test]
fn reserve_is_idempotent() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    a.add_free_range(0x1000, 0x6000);
    a.reserve_range(0x2000, 0x3001);
    a.reserve_range(0x2000, 0x3001);
    assert_eq!(a.free_frames(), 3);
}

#[test]
fn ranges_are_clamped() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    a.add_free_range(0, 0x1_0000_0000);
    assert_eq!(a.free_frames(), 64);

    let mut bm2 = bitmap(64);
    let mut c = BitmapFrameAllocator::new(&mut bm2, 0, 64);
    c.add_free_range(0x100000, 0x200000);
    assert_eq!(c.free_frames(), 0);
    c.add_free_range(0x5000, 0x1000); // end < start: ignored
    assert_eq!(c.free_frames(), 0);
}

#[test]
fn nonzero_base() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0x100000, 64);
    a.add_free_range(0, 0x1000000);
    assert_eq!(a.free_frames(), 64);
    let x = a.alloc().unwrap();
    assert!(x >= 0x100000 && x < 0x140000 && x % PAGE == 0);
    assert_eq!(a.free(0x0), Err(FreeError::OutOfRange));
    assert_eq!(a.free(x), Ok(()));
}

#[test]
fn all_allocations_unique_and_aligned() {
    let mut bm = bitmap(64);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 64);
    a.add_free_range(0, 0x40000);
    assert_eq!(a.free_frames(), 64);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..64 {
        let x = a.alloc().unwrap();
        assert!(x % PAGE == 0 && x < 0x40000);
        assert!(seen.insert(x), "duplicate frame {x:#x}");
    }
    assert_eq!(a.alloc(), None);
}

#[test]
fn tail_bits_are_never_handed_out() {
    // 65 frames -> 2 words; bits 65..127 must stay "used"
    let mut bm = bitmap(65);
    let mut a = BitmapFrameAllocator::new(&mut bm, 0, 65);
    a.add_free_range(0, 0x1_0000_0000);
    assert_eq!(a.free_frames(), 65);
    let mut n = 0;
    while a.alloc().is_some() {
        n += 1;
        assert!(n <= 65, "allocator handed out more frames than exist");
    }
    assert_eq!(n, 65);
}
