use gmem::*;

struct Ram {
    bytes: Vec<u8>,
    writes: usize,
}

impl Ram {
    fn new(n: usize) -> Self {
        Ram {
            bytes: vec![0; n],
            writes: 0,
        }
    }
}

impl PhysMem for Ram {
    fn write(&mut self, hpa: u64, data: &[u8]) {
        let h = hpa as usize;
        self.bytes[h..h + data.len()].copy_from_slice(data);
        self.writes += 1;
    }
    fn read(&self, hpa: u64, out: &mut [u8]) {
        let h = hpa as usize;
        out.copy_from_slice(&self.bytes[h..h + out.len()]);
    }
}

fn ext(gpa: u64, hpa: u64, len: u64) -> Extent {
    Extent { gpa, hpa, len }
}

fn two() -> Extents {
    let mut e = Extents::new();
    e.add(ext(0, 0x4000, 0x2000)).unwrap();
    e.add(ext(0x10000, 0x8000, 0x1000)).unwrap();
    e
}

#[test]
fn add_validation() {
    let mut e = Extents::new();
    assert_eq!(
        e.add(ext(0x1001, 0x2000, 0x1000)),
        Err(GmemError::Unaligned)
    );
    assert_eq!(
        e.add(ext(0x1000, 0x2001, 0x1000)),
        Err(GmemError::Unaligned)
    );
    assert_eq!(
        e.add(ext(0x1000, 0x2000, 0x1001)),
        Err(GmemError::Unaligned)
    );
    assert_eq!(e.add(ext(0x1000, 0x2000, 0)), Err(GmemError::Empty));
    assert_eq!(
        e.add(ext(0xFFFF_FFFF_FFFF_F000, 0x2000, 0x2000)),
        Err(GmemError::Overflow)
    );
    assert_eq!(e.len(), 0);
    assert!(e.is_empty());
}

#[test]
fn add_overlap_and_adjacency() {
    let mut e = Extents::new();
    e.add(ext(0, 0x4000, 0x2000)).unwrap();
    assert_eq!(e.add(ext(0x1000, 0x9000, 0x2000)), Err(GmemError::Overlap));
    assert_eq!(e.add(ext(0, 0x9000, 0x1000)), Err(GmemError::Overlap));
    assert_eq!(e.add(ext(0x2000, 0x9000, 0x1000)), Ok(()));
    assert_eq!(e.len(), 2);
    assert_eq!(e.total_bytes(), 0x3000);
}

#[test]
fn capacity_limit() {
    assert_eq!(MAX_EXTENTS, 64);
    let mut e = Extents::new();
    for i in 0..MAX_EXTENTS as u64 {
        e.add(ext(i * 0x1000, i * 0x1000, 0x1000)).unwrap();
    }
    assert_eq!(
        e.add(ext(0x100_0000, 0x100_0000, 0x1000)),
        Err(GmemError::Full)
    );
    assert_eq!(e.len(), MAX_EXTENTS);
}

#[test]
fn translate_rules() {
    let e = two();
    assert_eq!(e.translate(0x10, 8), Some(0x4010));
    assert_eq!(e.translate(0x1ff8, 8), Some(0x5ff8));
    assert_eq!(e.translate(0x1ff8, 9), None);
    assert_eq!(e.translate(0x2000, 1), None);
    assert_eq!(e.translate(0x10000, 0x1000), Some(0x8000));
    assert_eq!(e.translate(0x10000, 0x1001), None);
    assert_eq!(e.translate(u64::MAX, 2), None);
    assert_eq!(e.translate(0, 0), Some(0x4000));
    assert_eq!(e.translate(0x3000, 0), None);
    assert!(e.contains(0x10, 8));
    assert!(!e.contains(0x1ff8, 9));
}

#[test]
fn straddling_adjacent_extents_is_rejected() {
    let mut e = Extents::new();
    e.add(ext(0, 0x4000, 0x1000)).unwrap();
    e.add(ext(0x1000, 0x9000, 0x1000)).unwrap();
    assert_eq!(e.translate(0xff8, 16), None);
    assert_eq!(e.translate(0xff8, 8), Some(0x4ff8));
    assert_eq!(e.translate(0x1000, 8), Some(0x9000));
}

#[test]
fn copy_roundtrip() {
    let e = two();
    let mut ram = Ram::new(0x10000);
    assert_eq!(copy_to_guest(&e, &mut ram, 0x1000, b"hello"), Ok(()));
    assert_eq!(&ram.bytes[0x5000..0x5005], b"hello");
    let mut out = [0u8; 5];
    assert_eq!(copy_from_guest(&e, &ram, 0x1000, &mut out), Ok(()));
    assert_eq!(&out, b"hello");
    assert_eq!(copy_to_guest(&e, &mut ram, 0x10000, b"zz"), Ok(()));
    assert_eq!(&ram.bytes[0x8000..0x8002], b"zz");
}

#[test]
fn failed_copy_changes_nothing() {
    let e = two();
    let mut ram = Ram::new(0x10000);
    let before = ram.writes;
    assert_eq!(
        copy_to_guest(&e, &mut ram, 0x1ffd, b"abcdef"),
        Err(GmemError::Fault)
    );
    assert_eq!(ram.writes, before);
    assert_eq!(ram.bytes[0x5ffd], 0);
    let mut out = [0u8; 6];
    assert_eq!(
        copy_from_guest(&e, &ram, 0x1ffd, &mut out),
        Err(GmemError::Fault)
    );
    assert_eq!(
        copy_to_guest(&e, &mut ram, 0x5000_0000, b"x"),
        Err(GmemError::Fault)
    );
}

#[test]
fn empty_copy_is_always_ok() {
    let e = two();
    let mut ram = Ram::new(0x10000);
    assert_eq!(copy_to_guest(&e, &mut ram, 0xdead_0000, &[]), Ok(()));
    assert_eq!(ram.writes, 0);
    let mut out: [u8; 0] = [];
    assert_eq!(copy_from_guest(&e, &ram, 0xdead_0000, &mut out), Ok(()));
}

#[test]
fn zeroing() {
    let e = two();
    let mut ram = Ram::new(0x10000);
    for b in ram.bytes[0x4000..0x6000].iter_mut() {
        *b = 0xAA;
    }
    assert_eq!(zero_guest(&e, &mut ram, 0x100, 0x1800), Ok(()));
    assert!(ram.bytes[0x4100..0x5900].iter().all(|&b| b == 0));
    assert_eq!(ram.bytes[0x40ff], 0xAA);
    assert_eq!(ram.bytes[0x5900], 0xAA);
    assert_eq!(
        zero_guest(&e, &mut ram, 0x1000, 0x2000),
        Err(GmemError::Fault)
    );
    assert_eq!(ram.bytes[0x5000], 0xAA);
    assert_eq!(zero_guest(&e, &mut ram, 0x1000, 0), Ok(()));
}
