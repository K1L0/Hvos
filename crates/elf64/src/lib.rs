//! Minimal no_std, no-alloc ELF64 (x86-64, little-endian, ET_EXEC) parser and image loader.
#![no_std]

pub const MAX_SEGMENTS: usize = 8;
pub const PT_LOAD: u32 = 1;
pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

const EHDR_SIZE: usize = 64;
const MIN_PHENTSIZE: usize = 56;
const ET_EXEC: u16 = 2;
const EM_X86_64: u16 = 0x3e;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ElfError {
    TooShort,
    BadMagic,
    Not64Bit,
    NotLittleEndian,
    BadVersion,
    NotExecutable,
    BadMachine,
    TooManySegments,
    InvalidSegment,
    OutOfBounds,
    ZeroMemSize,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Segment {
    pub vaddr: u64,
    pub paddr: u64,
    pub offset: usize,
    pub filesz: usize,
    pub memsz: usize,
    pub flags: u32,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct ElfInfo {
    pub entry: u64,
    pub segments: [Segment; MAX_SEGMENTS],
    pub count: usize,
}

pub trait ImageSink {
    fn write(&mut self, gpa: u64, data: &[u8]) -> Result<(), ()>;
    fn zero(&mut self, gpa: u64, len: usize) -> Result<(), ()>;
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

pub fn parse_elf64(bytes: &[u8]) -> Result<ElfInfo, ElfError> {
    if bytes.len() < EHDR_SIZE {
        return Err(ElfError::TooShort);
    }
    if bytes[0..4] != [0x7f, b'E', b'L', b'F'] {
        return Err(ElfError::BadMagic);
    }
    if bytes[4] != 2 {
        return Err(ElfError::Not64Bit);
    }
    if bytes[5] != 1 {
        return Err(ElfError::NotLittleEndian);
    }
    if bytes[6] != 1 {
        return Err(ElfError::BadVersion);
    }
    if u16_at(bytes, 16) != ET_EXEC {
        return Err(ElfError::NotExecutable);
    }
    if u16_at(bytes, 18) != EM_X86_64 {
        return Err(ElfError::BadMachine);
    }
    let entry = u64_at(bytes, 24);
    let phoff = u64_at(bytes, 32);
    let phentsize = u16_at(bytes, 54) as usize;
    let phnum = u16_at(bytes, 56) as usize;

    let empty = Segment {
        vaddr: 0,
        paddr: 0,
        offset: 0,
        filesz: 0,
        memsz: 0,
        flags: 0,
    };
    let mut info = ElfInfo {
        entry,
        segments: [empty; MAX_SEGMENTS],
        count: 0,
    };
    if phnum == 0 {
        return Ok(info);
    }
    if phentsize < MIN_PHENTSIZE {
        return Err(ElfError::InvalidSegment);
    }
    let phoff = usize::try_from(phoff).map_err(|_| ElfError::OutOfBounds)?;
    let table_len = phnum.checked_mul(phentsize).ok_or(ElfError::OutOfBounds)?;
    let table_end = phoff.checked_add(table_len).ok_or(ElfError::OutOfBounds)?;
    if table_end > bytes.len() {
        return Err(ElfError::OutOfBounds);
    }

    for i in 0..phnum {
        let o = phoff + i * phentsize;
        if u32_at(bytes, o) != PT_LOAD {
            continue;
        }
        let flags = u32_at(bytes, o + 4);
        let offset = u64_at(bytes, o + 8);
        let vaddr = u64_at(bytes, o + 16);
        let paddr = u64_at(bytes, o + 24);
        let filesz = u64_at(bytes, o + 32);
        let memsz = u64_at(bytes, o + 40);

        if memsz == 0 {
            return Err(ElfError::ZeroMemSize);
        }
        if filesz > memsz {
            return Err(ElfError::InvalidSegment);
        }
        let offset = usize::try_from(offset).map_err(|_| ElfError::OutOfBounds)?;
        let filesz = usize::try_from(filesz).map_err(|_| ElfError::OutOfBounds)?;
        let memsz = usize::try_from(memsz).map_err(|_| ElfError::InvalidSegment)?;
        let end = offset.checked_add(filesz).ok_or(ElfError::OutOfBounds)?;
        if end > bytes.len() {
            return Err(ElfError::OutOfBounds);
        }
        if info.count >= MAX_SEGMENTS {
            return Err(ElfError::TooManySegments);
        }
        info.segments[info.count] = Segment {
            vaddr,
            paddr,
            offset,
            filesz,
            memsz,
            flags,
        };
        info.count += 1;
    }
    Ok(info)
}

pub fn load_elf64<S: ImageSink>(bytes: &[u8], sink: &mut S) -> Result<u64, ElfError> {
    let info = parse_elf64(bytes)?;
    for seg in &info.segments[..info.count] {
        let base = if seg.paddr == 0 { seg.vaddr } else { seg.paddr };
        sink.write(base, &bytes[seg.offset..seg.offset + seg.filesz])
            .map_err(|_| ElfError::OutOfBounds)?;
        let bss = seg.memsz - seg.filesz;
        if bss > 0 {
            let bss_base = base
                .checked_add(seg.filesz as u64)
                .ok_or(ElfError::OutOfBounds)?;
            sink.zero(bss_base, bss)
                .map_err(|_| ElfError::OutOfBounds)?;
        }
    }
    Ok(info.entry)
}
