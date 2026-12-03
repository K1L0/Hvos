#![no_std]

pub const MAX_EXTENTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    pub gpa: u64,
    pub hpa: u64,
    pub len: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GmemError {
    Empty,
    Unaligned,
    Overflow,
    Overlap,
    Full,
    Fault,
}

pub struct Extents {
    entries: [Extent; MAX_EXTENTS],
    count: usize,
}

impl Default for Extents {
    fn default() -> Self {
        Self::new()
    }
}

impl Extents {
    pub const fn new() -> Self {
        Self {
            entries: [Extent {
                gpa: 0,
                hpa: 0,
                len: 0,
            }; MAX_EXTENTS],
            count: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries[..self.count].iter().map(|e| e.len).sum()
    }

    pub fn add(&mut self, e: Extent) -> Result<(), GmemError> {
        if e.len == 0 {
            return Err(GmemError::Empty);
        }
        if (e.gpa | e.hpa | e.len) & 4095 != 0 {
            return Err(GmemError::Unaligned);
        }
        let end = e.gpa.checked_add(e.len).ok_or(GmemError::Overflow)?;
        for old in &self.entries[..self.count] {
            if e.gpa < old.gpa + old.len && old.gpa < end {
                return Err(GmemError::Overlap);
            }
        }
        if self.count == MAX_EXTENTS {
            return Err(GmemError::Full);
        }
        self.entries[self.count] = e;
        self.count += 1;
        Ok(())
    }

    pub fn translate(&self, gpa: u64, len: u64) -> Option<u64> {
        let end = gpa.checked_add(len)?;
        for e in &self.entries[..self.count] {
            if gpa >= e.gpa && gpa < e.gpa + e.len && end <= e.gpa + e.len {
                let hpa = e.hpa.checked_add(gpa - e.gpa)?;
                hpa.checked_add(len)?;
                return Some(hpa);
            }
        }
        None
    }

    /// Longest run starting at `gpa` that lies in ONE extent, capped at `max_len`.
    /// Returns `(hpa, run_len)`; `None` when `gpa` is unmapped or `max_len == 0`.
    pub fn run(&self, gpa: u64, max_len: u64) -> Option<(u64, u64)> {
        if max_len == 0 {
            return None;
        }
        for e in &self.entries[..self.count] {
            if gpa >= e.gpa && gpa - e.gpa < e.len {
                let off = gpa - e.gpa;
                let hpa = e.hpa.checked_add(off)?;
                return Some((hpa, max_len.min(e.len - off)));
            }
        }
        None
    }

    /// True when every byte of `gpa..gpa+len` is mapped, possibly spanning several
    /// extents. An empty range is trivially covered.
    pub fn covers(&self, gpa: u64, len: u64) -> bool {
        let Some(end) = gpa.checked_add(len) else {
            return false;
        };
        let mut cur = gpa;
        while cur < end {
            match self.run(cur, end - cur) {
                Some((_, n)) => cur += n,
                None => return false,
            }
        }
        true
    }

    pub fn contains(&self, gpa: u64, len: u64) -> bool {
        self.translate(gpa, len).is_some()
    }
}

pub trait PhysMem {
    fn write(&mut self, hpa: u64, data: &[u8]);
    fn read(&self, hpa: u64, out: &mut [u8]);
}

pub fn copy_to_guest(
    ex: &Extents,
    mem: &mut impl PhysMem,
    gpa: u64,
    data: &[u8],
) -> Result<(), GmemError> {
    if data.is_empty() {
        return Ok(());
    }
    let hpa = ex
        .translate(gpa, data.len() as u64)
        .ok_or(GmemError::Fault)?;
    mem.write(hpa, data);
    Ok(())
}

pub fn copy_from_guest(
    ex: &Extents,
    mem: &impl PhysMem,
    gpa: u64,
    out: &mut [u8],
) -> Result<(), GmemError> {
    if out.is_empty() {
        return Ok(());
    }
    let hpa = ex
        .translate(gpa, out.len() as u64)
        .ok_or(GmemError::Fault)?;
    mem.read(hpa, out);
    Ok(())
}

pub fn zero_guest(
    ex: &Extents,
    mem: &mut impl PhysMem,
    gpa: u64,
    mut len: u64,
) -> Result<(), GmemError> {
    if len == 0 {
        return Ok(());
    }
    let mut hpa = ex.translate(gpa, len).ok_or(GmemError::Fault)?;
    let zeros = [0u8; 4096];
    while len != 0 {
        let chunk = len.min(zeros.len() as u64) as usize;
        mem.write(hpa, &zeros[..chunk]);
        hpa += chunk as u64;
        len -= chunk as u64;
    }
    Ok(())
}

#[cfg(test)]
mod multi_extent_tests {
    use super::*;
    /// Two non-contiguous extents: GPA 0..0x4000 -> HPA 0x10000, GPA 0x10000..0x12000 -> HPA 0x80000.
    fn two() -> Extents {
        let mut ex = Extents::new();
        ex.add(Extent {
            gpa: 0,
            hpa: 0x10000,
            len: 0x4000,
        })
        .unwrap();
        ex.add(Extent {
            gpa: 0x10000,
            hpa: 0x80000,
            len: 0x2000,
        })
        .unwrap();
        ex
    }

    #[test]
    fn gpa_to_hva_across_two_extents() {
        let ex = two();
        assert_eq!(ex.run(0x100, 0x10), Some((0x10100, 0x10)));
        assert_eq!(ex.run(0x10010, 0x20), Some((0x80010, 0x20)));
        // run is clipped at the extent end
        assert_eq!(ex.run(0x3ff0, 0x100), Some((0x13ff0, 0x10)));
        // hole between the extents, and past the end
        assert_eq!(ex.run(0x4000, 8), None);
        assert_eq!(ex.run(0x12000, 8), None);
        assert_eq!(ex.run(0x100, 0), None);
    }

    #[test]
    fn covers_requires_every_byte_mapped() {
        let ex = two();
        assert!(ex.covers(0, 0x4000));
        assert!(ex.covers(0x10000, 0x2000));
        assert!(ex.covers(0x5000, 0)); // empty
        assert!(!ex.covers(0x3ff0, 0x20)); // crosses into the hole
        assert!(!ex.covers(0xff00, 0x200));
        assert!(!ex.covers(u64::MAX - 4, 16));

        // Adjacent-in-GPA but not-in-HPA extents are covered as one range.
        let mut adj = Extents::new();
        adj.add(Extent {
            gpa: 0,
            hpa: 0x40000,
            len: 0x1000,
        })
        .unwrap();
        adj.add(Extent {
            gpa: 0x1000,
            hpa: 0x20000,
            len: 0x1000,
        })
        .unwrap();
        assert!(adj.covers(0xff0, 0x20));
        assert_eq!(adj.run(0xff0, 0x20), Some((0x40ff0, 0x10)));
        assert_eq!(adj.run(0x1000, 0x10), Some((0x20000, 0x10)));
    }
}
