use npt::*;
use std::collections::HashMap;

struct Mem {
    tables: HashMap<u64, Box<[u64; 512]>>,
    next: u64,
    limit: usize,
}

impl Mem {
    fn new(limit: usize) -> Self {
        Mem {
            tables: HashMap::new(),
            next: 0x8000_0000,
            limit,
        }
    }
    fn count(&self) -> usize {
        self.tables.len()
    }
}

impl TableMem for Mem {
    fn alloc_table(&mut self) -> Option<u64> {
        if self.tables.len() >= self.limit {
            return None;
        }
        let pa = self.next;
        self.next += 4096;
        self.tables.insert(pa, Box::new([0u64; 512]));
        Some(pa)
    }
    fn table(&mut self, pa: u64) -> &mut [u64; 512] {
        self.tables.get_mut(&pa).expect("table pa not allocated")
    }
}

fn setup() -> (Mem, Npt) {
    let mut m = Mem::new(1000);
    let n = Npt::new(&mut m).expect("root table");
    (m, n)
}

#[test]
fn constants() {
    assert_eq!(P, 1);
    assert_eq!(RW, 2);
    assert_eq!(US, 4);
    assert_eq!(LARGE, 0x80);
    assert_eq!(NX, 1u64 << 63);
    assert_eq!(ADDR_MASK, 0x000F_FFFF_FFFF_F000);
    assert_eq!(PageSize::Size4K.bytes(), 4096);
    assert_eq!(PageSize::Size2M.bytes(), 1 << 21);
    assert_eq!(PageSize::Size1G.bytes(), 1 << 30);
    assert_eq!(Perm::R, Perm(1));
    assert_eq!(Perm::RW, Perm(3));
    assert_eq!(Perm::RX, Perm(5));
    assert_eq!(Perm::RWX, Perm(7));
}

#[test]
fn new_allocates_a_zeroed_root() {
    let mut m = Mem::new(1000);
    let n = Npt::new(&mut m).unwrap();
    assert_eq!(n.root(), 0x8000_0000);
    assert_eq!(m.count(), 1);
    assert!(m.table(n.root()).iter().all(|&e| e == 0));
    let mut none = Mem::new(0);
    assert!(Npt::new(&mut none).is_none());
}

#[test]
fn map_4k_entry_encoding() {
    let (mut m, mut n) = setup();
    n.map(&mut m, 0x5000, 0x1234000, PageSize::Size4K, Perm::RWX)
        .unwrap();
    assert_eq!(m.count(), 4);
    assert_eq!(m.table(0x8000_0000)[0], 0x8000_1000 | 7);
    assert_eq!(m.table(0x8000_1000)[0], 0x8000_2000 | 7);
    assert_eq!(m.table(0x8000_2000)[0], 0x8000_3000 | 7);
    assert_eq!(m.table(0x8000_3000)[5], 0x0123_4007);
}

#[test]
fn permission_encoding() {
    let (mut m, mut n) = setup();
    let perms = [Perm::R, Perm::RW, Perm::RX, Perm::RWX];
    for (i, p) in perms.iter().enumerate() {
        let gpa = 0x1000 * (i as u64 + 1);
        let hpa = 0x10_0000 + gpa;
        n.map(&mut m, gpa, hpa, PageSize::Size4K, *p).unwrap();
    }
    assert_eq!(m.table(0x8000_3000)[1], 0x10_1000 | P | US | NX);
    assert_eq!(m.table(0x8000_3000)[2], 0x10_2000 | P | US | RW | NX);
    assert_eq!(m.table(0x8000_3000)[3], 0x10_3000 | P | US);
    assert_eq!(m.table(0x8000_3000)[4], 0x10_4000 | P | US | RW);
    for (i, p) in perms.iter().enumerate() {
        let gpa = 0x1000 * (i as u64 + 1);
        let t = n.translate(&mut m, gpa).unwrap();
        assert_eq!(t.perm, *p);
        assert_eq!(t.size, PageSize::Size4K);
    }
}

#[test]
fn bad_permissions_are_rejected_before_any_allocation() {
    let (mut m, mut n) = setup();
    for p in [0u8, 2, 4, 6, 8, 0xFF] {
        assert_eq!(
            n.map(&mut m, 0x1000, 0x2000, PageSize::Size4K, Perm(p)),
            Err(NptError::BadPerm),
            "perm {p}"
        );
    }
    assert_eq!(m.count(), 1);
    for p in [1u8, 3, 5, 7] {
        let gpa = 0x1000 * p as u64;
        assert_eq!(
            n.map(&mut m, gpa, 0x10_0000, PageSize::Size4K, Perm(p)),
            Ok(())
        );
    }
}

#[test]
fn alignment_and_range_errors() {
    let (mut m, mut n) = setup();
    let k4 = PageSize::Size4K;
    let m2 = PageSize::Size2M;
    let g1 = PageSize::Size1G;
    assert_eq!(
        n.map(&mut m, 0x5001, 0x1000, k4, Perm::RWX),
        Err(NptError::Unaligned)
    );
    assert_eq!(
        n.map(&mut m, 0x5000, 0x1001, k4, Perm::RWX),
        Err(NptError::Unaligned)
    );
    assert_eq!(
        n.map(&mut m, 0x1000, 0x4000_0000, m2, Perm::RWX),
        Err(NptError::Unaligned)
    );
    assert_eq!(
        n.map(&mut m, 0x20_0000, 0x1000, m2, Perm::RWX),
        Err(NptError::Unaligned)
    );
    assert_eq!(
        n.map(&mut m, 0x20_0000, 0x4000_0000, g1, Perm::RWX),
        Err(NptError::Unaligned)
    );
    assert_eq!(
        n.map(&mut m, 0x1000, 1u64 << 52, k4, Perm::RWX),
        Err(NptError::Unaligned)
    );
    assert_eq!(
        n.map(&mut m, 1u64 << 48, 0x1000, k4, Perm::RWX),
        Err(NptError::OutOfRange)
    );
    assert_eq!(m.count(), 1);
}

#[test]
fn translate_4k_roundtrip() {
    let (mut m, mut n) = setup();
    n.map(&mut m, 0x7000, 0xABC000, PageSize::Size4K, Perm::RW)
        .unwrap();
    assert_eq!(
        n.translate(&mut m, 0x7123),
        Some(Translation {
            hpa: 0xABC123,
            perm: Perm::RW,
            size: PageSize::Size4K
        })
    );
    assert_eq!(n.translate(&mut m, 0x8000), None);
    assert_eq!(n.translate(&mut m, 0x7000_0000), None);
    assert_eq!(n.translate(&mut m, 1u64 << 48), None);
}

#[test]
fn large_pages() {
    let (mut m, mut n) = setup();
    n.map(&mut m, 0x20_0000, 0x4000_0000, PageSize::Size2M, Perm::RWX)
        .unwrap();
    n.map(
        &mut m,
        0x4000_0000,
        0x8_0000_0000,
        PageSize::Size1G,
        Perm::RX,
    )
    .unwrap();
    assert_eq!(m.table(0x8000_2000)[1], 0x4000_0000 | P | US | RW | LARGE);
    assert_eq!(m.table(0x8000_1000)[1], 0x8_0000_0000 | P | US | LARGE);
    assert_eq!(
        n.translate(&mut m, 0x20_1234),
        Some(Translation {
            hpa: 0x4000_1234,
            perm: Perm::RWX,
            size: PageSize::Size2M
        })
    );
    assert_eq!(
        n.translate(&mut m, 0x4012_3456),
        Some(Translation {
            hpa: 0x8_0012_3456,
            perm: Perm::RX,
            size: PageSize::Size1G
        })
    );
}

#[test]
fn double_map_4k_is_already_mapped() {
    let (mut m, mut n) = setup();
    let k4 = PageSize::Size4K;
    n.map(&mut m, 0x1000, 0x2000, k4, Perm::RWX).unwrap();
    assert_eq!(
        n.map(&mut m, 0x1000, 0x3000, k4, Perm::RWX),
        Err(NptError::AlreadyMapped)
    );
}

#[test]
fn small_page_inside_large_page_overlaps() {
    let (mut m, mut n) = setup();
    n.map(&mut m, 0x20_0000, 0x4000_0000, PageSize::Size2M, Perm::RWX)
        .unwrap();
    assert_eq!(
        n.map(&mut m, 0x20_1000, 0x5000, PageSize::Size4K, Perm::RWX),
        Err(NptError::Overlap)
    );
}

#[test]
fn large_page_over_existing_table_overlaps() {
    let (mut m, mut n) = setup();
    n.map(&mut m, 0x40_1000, 0x5000, PageSize::Size4K, Perm::RWX)
        .unwrap();
    assert_eq!(
        n.map(&mut m, 0x40_0000, 0x4000_0000, PageSize::Size2M, Perm::RWX),
        Err(NptError::Overlap)
    );
    let (mut m2, mut n2) = setup();
    n2.map(&mut m2, 0x8000_1000, 0x5000, PageSize::Size4K, Perm::RWX)
        .unwrap();
    assert_eq!(
        n2.map(
            &mut m2,
            0x8000_0000,
            0x4000_0000,
            PageSize::Size1G,
            Perm::RWX
        ),
        Err(NptError::Overlap)
    );
}

#[test]
fn double_map_large_is_already_mapped() {
    let (mut m, mut n) = setup();
    n.map(&mut m, 0x60_0000, 0x4000_0000, PageSize::Size2M, Perm::RWX)
        .unwrap();
    assert_eq!(
        n.map(&mut m, 0x60_0000, 0x4020_0000, PageSize::Size2M, Perm::RWX),
        Err(NptError::AlreadyMapped)
    );
    let (mut m2, mut n2) = setup();
    n2.map(
        &mut m2,
        0x4000_0000,
        0x8000_0000,
        PageSize::Size1G,
        Perm::RWX,
    )
    .unwrap();
    assert_eq!(
        n2.map(&mut m2, 0x4000_0000, 0x20_0000, PageSize::Size2M, Perm::RWX),
        Err(NptError::Overlap)
    );
    assert_eq!(
        n2.map(
            &mut m2,
            0x4000_0000,
            0x8000_0000,
            PageSize::Size1G,
            Perm::RWX
        ),
        Err(NptError::AlreadyMapped)
    );
}

#[test]
fn map_range_uses_largest_pages() {
    let (mut m, mut n) = setup();
    let base = 0x4000_0000u64;
    n.map_range(
        &mut m,
        0x1F_F000,
        base + 0x1F_F000,
        0x20_2000,
        Perm::RWX,
        PageSize::Size2M,
    )
    .unwrap();
    assert_eq!(
        n.translate(&mut m, 0x1F_F000).unwrap().size,
        PageSize::Size4K
    );
    assert_eq!(
        n.translate(&mut m, 0x20_0010),
        Some(Translation {
            hpa: base + 0x20_0010,
            perm: Perm::RWX,
            size: PageSize::Size2M
        })
    );
    assert_eq!(
        n.translate(&mut m, 0x40_0000).unwrap().size,
        PageSize::Size4K
    );
    assert_eq!(n.translate(&mut m, 0x40_1000), None);
}

#[test]
fn map_range_respects_the_page_size_limit() {
    let (mut m, mut n) = setup();
    let base = 0x4000_0000u64;
    n.map_range(
        &mut m,
        0x1F_F000,
        base + 0x1F_F000,
        0x20_2000,
        Perm::RWX,
        PageSize::Size4K,
    )
    .unwrap();
    for gpa in [0x1F_F000u64, 0x20_0000, 0x40_0000] {
        assert_eq!(n.translate(&mut m, gpa).unwrap().size, PageSize::Size4K);
    }
}

#[test]
fn map_range_gigabyte_pages() {
    let (mut m, mut n) = setup();
    n.map_range(
        &mut m,
        0,
        0x1_0000_0000,
        2u64 << 30,
        Perm::RWX,
        PageSize::Size1G,
    )
    .unwrap();
    assert_eq!(
        n.translate(&mut m, 0x7FFF_FFFF),
        Some(Translation {
            hpa: 0x1_7FFF_FFFF,
            perm: Perm::RWX,
            size: PageSize::Size1G
        })
    );
    assert_eq!(m.count(), 2);
}

#[test]
fn map_range_edge_cases() {
    let (mut m, mut n) = setup();
    assert_eq!(
        n.map_range(&mut m, 0x1000, 0x2000, 0, Perm::RWX, PageSize::Size2M),
        Ok(())
    );
    assert_eq!(
        n.map_range(&mut m, 0x1000, 0x2000, 0x1800, Perm::RWX, PageSize::Size2M),
        Err(NptError::Unaligned)
    );
    assert_eq!(m.count(), 1);
    let (mut m2, mut n2) = setup();
    n2.map(&mut m2, 0x3000, 0x9000, PageSize::Size4K, Perm::RWX)
        .unwrap();
    assert_eq!(
        n2.map_range(
            &mut m2,
            0x2000,
            0x20_0000,
            0x3000,
            Perm::RWX,
            PageSize::Size4K
        ),
        Err(NptError::AlreadyMapped)
    );
    assert!(n2.translate(&mut m2, 0x2000).is_some());
}

#[test]
fn out_of_memory() {
    let mut m = Mem::new(2);
    let mut n = Npt::new(&mut m).unwrap();
    assert_eq!(
        n.map(&mut m, 0x1000, 0x2000, PageSize::Size4K, Perm::RWX),
        Err(NptError::OutOfMemory)
    );
}

#[test]
fn unmap_4k() {
    let (mut m, mut n) = setup();
    let k4 = PageSize::Size4K;
    n.map(&mut m, 0x7000, 0xABC000, k4, Perm::RW).unwrap();
    assert_eq!(n.unmap_4k(&mut m, 0x7000), Ok(0xABC000));
    assert_eq!(n.translate(&mut m, 0x7000), None);
    assert_eq!(n.unmap_4k(&mut m, 0x7000), Err(NptError::NotMapped));
    assert_eq!(n.unmap_4k(&mut m, 0x9000), Err(NptError::NotMapped));
    assert_eq!(n.unmap_4k(&mut m, 0x80_0000_0000), Err(NptError::NotMapped));
    assert_eq!(n.unmap_4k(&mut m, 0x7001), Err(NptError::Unaligned));
    n.map(&mut m, 0x20_0000, 0x4000_0000, PageSize::Size2M, Perm::RWX)
        .unwrap();
    assert_eq!(n.unmap_4k(&mut m, 0x20_1000), Err(NptError::LargePage));
    assert_eq!(n.unmap_4k(&mut m, 0x20_0000), Err(NptError::LargePage));
}

#[test]
fn remap_4k() {
    let (mut m, mut n) = setup();
    let k4 = PageSize::Size4K;
    n.map(&mut m, 0x7000, 0x10_0000, k4, Perm::RWX).unwrap();
    n.map(&mut m, 0x8000, 0x30_0000, k4, Perm::RW).unwrap();
    assert_eq!(
        n.remap_4k(&mut m, 0x7000, 0x20_0000, Perm::R),
        Ok(0x10_0000)
    );
    assert_eq!(
        n.translate(&mut m, 0x7008),
        Some(Translation {
            hpa: 0x20_0008,
            perm: Perm::R,
            size: k4
        })
    );
    assert_eq!(
        n.translate(&mut m, 0x8000),
        Some(Translation {
            hpa: 0x30_0000,
            perm: Perm::RW,
            size: k4
        })
    );
    assert_eq!(
        n.remap_4k(&mut m, 0x9000, 0x20_0000, Perm::R),
        Err(NptError::NotMapped)
    );
    assert_eq!(
        n.remap_4k(&mut m, 0x7000, 0x20_0000, Perm(2)),
        Err(NptError::BadPerm)
    );
    assert_eq!(
        n.remap_4k(&mut m, 0x7000, 0x20_0001, Perm::R),
        Err(NptError::Unaligned)
    );
    assert_eq!(
        n.remap_4k(&mut m, 0x7001, 0x20_0000, Perm::R),
        Err(NptError::Unaligned)
    );
    assert_eq!(n.translate(&mut m, 0x7000).unwrap().hpa, 0x20_0000);
    n.map(&mut m, 0x40_0000, 0x4000_0000, PageSize::Size2M, Perm::RWX)
        .unwrap();
    assert_eq!(
        n.remap_4k(&mut m, 0x40_1000, 0x1000, Perm::R),
        Err(NptError::LargePage)
    );
}

#[test]
fn many_pages_cross_table_boundaries() {
    let (mut m, mut n) = setup();
    for i in 0..600u64 {
        n.map(
            &mut m,
            i * 4096,
            0x3000_0000 + i * 4096,
            PageSize::Size4K,
            Perm::RWX,
        )
        .unwrap();
    }
    assert_eq!(m.count(), 5);
    for i in 0..600u64 {
        let t = n.translate(&mut m, i * 4096 + 7).unwrap();
        assert_eq!(t.hpa, 0x3000_0000 + i * 4096 + 7);
    }
}

#[test]
fn high_addresses() {
    let (mut m, mut n) = setup();
    let k4 = PageSize::Size4K;
    let pairs = [
        (0x7F_FFFF_F000u64, 0x1000u64),
        (0x80_0000_0000, 0x2000),
        ((1u64 << 48) - 4096, 0x3000),
    ];
    for (g, h) in pairs {
        n.map(&mut m, g, h, k4, Perm::RWX).unwrap();
        assert_eq!(n.translate(&mut m, g).unwrap().hpa, h);
    }
    assert_eq!(
        n.map(&mut m, 1u64 << 48, 0x1000, k4, Perm::RWX),
        Err(NptError::OutOfRange)
    );
}
