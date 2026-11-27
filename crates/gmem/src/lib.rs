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
