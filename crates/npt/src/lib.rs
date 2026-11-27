#![no_std]

pub const P: u64 = 1;
pub const RW: u64 = 2;
pub const US: u64 = 4;
pub const LARGE: u64 = 1 << 7;
pub const NX: u64 = 1 << 63;
pub const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Perm(pub u8);

impl Perm {
    pub const R: Self = Self(1);
    pub const RW: Self = Self(3);
    pub const RX: Self = Self(5);
    pub const RWX: Self = Self(7);

    fn validate(self) -> Result<(), NptError> {
        match self.0 {
            1 | 3 | 5 | 7 => Ok(()),
            _ => Err(NptError::BadPerm),
        }
    }

    fn flags(self) -> u64 {
        P | US | if self.0 & 2 != 0 { RW } else { 0 } | if self.0 & 4 == 0 { NX } else { 0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PageSize {
    Size4K,
    Size2M,
    Size1G,
}

impl PageSize {
    pub const fn bytes(self) -> u64 {
        1 << (12 + 9 * (self.level() - 1))
    }

    const fn level(self) -> u32 {
        match self {
            Self::Size4K => 1,
            Self::Size2M => 2,
            Self::Size1G => 3,
        }
    }
}

pub trait TableMem {
    fn alloc_table(&mut self) -> Option<u64>;
    fn table(&mut self, pa: u64) -> &mut [u64; 512];
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum NptError {
    Unaligned,
    OutOfRange,
    BadPerm,
    AlreadyMapped,
    Overlap,
    OutOfMemory,
    NotMapped,
    LargePage,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Translation {
    pub hpa: u64,
    pub perm: Perm,
    pub size: PageSize,
}

pub struct Npt {
    root: u64,
}

fn index(gpa: u64, level: u32) -> usize {
    ((gpa >> (12 + 9 * (level - 1))) & 0x1ff) as usize
}

impl Npt {
    pub fn new(mem: &mut impl TableMem) -> Option<Self> {
        Some(Self {
            root: mem.alloc_table()?,
        })
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    pub fn map(
        &mut self,
        mem: &mut impl TableMem,
        gpa: u64,
        hpa: u64,
        size: PageSize,
        perm: Perm,
    ) -> Result<(), NptError> {
        perm.validate()?;
        if gpa >= 1 << 48 {
            return Err(NptError::OutOfRange);
        }
        if (gpa | hpa) & (size.bytes() - 1) != 0 || hpa >> 52 != 0 {
            return Err(NptError::Unaligned);
        }
        let mut table = self.root;
        for level in (size.level() + 1..=4).rev() {
            let slot = index(gpa, level);
            let entry = mem.table(table)[slot];
            if entry & P == 0 {
                let next = mem.alloc_table().ok_or(NptError::OutOfMemory)?;
                mem.table(table)[slot] = next | P | RW | US;
                table = next;
            } else {
                if level <= 3 && entry & LARGE != 0 {
                    return Err(NptError::Overlap);
                }
                table = entry & ADDR_MASK;
            }
        }
        let leaf = &mut mem.table(table)[index(gpa, size.level())];
        if *leaf & P != 0 {
            return Err(if size == PageSize::Size4K || *leaf & LARGE != 0 {
                NptError::AlreadyMapped
            } else {
                NptError::Overlap
            });
        }
        *leaf = hpa | perm.flags() | if size == PageSize::Size4K { 0 } else { LARGE };
        Ok(())
    }

    pub fn map_range(
        &mut self,
        mem: &mut impl TableMem,
        mut gpa: u64,
        mut hpa: u64,
        mut len: u64,
        perm: Perm,
        max: PageSize,
    ) -> Result<(), NptError> {
        if (gpa | hpa | len) & 4095 != 0 {
            return Err(NptError::Unaligned);
        }
        while len != 0 {
            let size = [PageSize::Size1G, PageSize::Size2M, PageSize::Size4K]
                .into_iter()
                .find(|s| {
                    s.bytes() <= max.bytes()
                        && s.bytes() <= len
                        && (gpa | hpa) & (s.bytes() - 1) == 0
                })
                .unwrap();
            self.map(mem, gpa, hpa, size, perm)?;
            len -= size.bytes();
            if len != 0 {
                gpa += size.bytes();
                hpa += size.bytes();
            }
        }
        Ok(())
    }

    pub fn translate(&self, mem: &mut impl TableMem, gpa: u64) -> Option<Translation> {
        if gpa >= 1 << 48 {
            return None;
        }
        let mut table = self.root;
        for level in (1..=4).rev() {
            let entry = mem.table(table)[index(gpa, level)];
            if entry & P == 0 {
                return None;
            }
            let size = match level {
                1 => Some(PageSize::Size4K),
                2 if entry & LARGE != 0 => Some(PageSize::Size2M),
                3 if entry & LARGE != 0 => Some(PageSize::Size1G),
                _ => None,
            };
            if let Some(size) = size {
                return Some(Translation {
                    hpa: (entry & ADDR_MASK & !(size.bytes() - 1)) + (gpa & (size.bytes() - 1)),
                    perm: Perm(
                        1 | if entry & RW != 0 { 2 } else { 0 }
                            | if entry & NX == 0 { 4 } else { 0 },
                    ),
                    size,
                });
            }
            table = entry & ADDR_MASK;
        }
        None
    }

    fn leaf_4k<'a>(&self, mem: &'a mut impl TableMem, gpa: u64) -> Result<&'a mut u64, NptError> {
        if gpa >= 1 << 48 {
            return Err(NptError::NotMapped);
        }
        let mut table = self.root;
        for level in (2..=4).rev() {
            let entry = mem.table(table)[index(gpa, level)];
            if entry & P == 0 {
                return Err(NptError::NotMapped);
            }
            if level <= 3 && entry & LARGE != 0 {
                return Err(NptError::LargePage);
            }
            table = entry & ADDR_MASK;
        }
        let leaf = &mut mem.table(table)[index(gpa, 1)];
        if *leaf & P == 0 {
            return Err(NptError::NotMapped);
        }
        Ok(leaf)
    }

    pub fn unmap_4k(&mut self, mem: &mut impl TableMem, gpa: u64) -> Result<u64, NptError> {
        if gpa & 4095 != 0 {
            return Err(NptError::Unaligned);
        }
        let leaf = self.leaf_4k(mem, gpa)?;
        let old = *leaf & ADDR_MASK;
        *leaf = 0;
        Ok(old)
    }

    pub fn remap_4k(
        &mut self,
        mem: &mut impl TableMem,
        gpa: u64,
        new_hpa: u64,
        perm: Perm,
    ) -> Result<u64, NptError> {
        perm.validate()?;
        if (gpa | new_hpa) & 4095 != 0 || new_hpa >> 52 != 0 {
            return Err(NptError::Unaligned);
        }
        let leaf = self.leaf_4k(mem, gpa)?;
        let old = *leaf & ADDR_MASK;
        *leaf = new_hpa | perm.flags();
        Ok(old)
    }
}
