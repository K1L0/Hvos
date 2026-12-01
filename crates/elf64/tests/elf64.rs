use elf64::*;

fn make_elf(
    class: u8,
    endian: u8,
    version: u8,
    e_type: u16,
    machine: u16,
    entry: u64,
    phdrs: &[(u32, u32, u64, u64, u64, u64, u64)],
    payload: &[u8],
) -> Vec<u8> {
    let ehdr_size = 64usize;
    let phentsize = 56usize;
    let phoff = ehdr_size;
    let data_start = phoff + phdrs.len() * phentsize;
    let total = data_start + payload.len();
    let mut buf = vec![0u8; total];

    buf[0..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
    buf[4] = class;
    buf[5] = endian;
    buf[6] = version;
    buf[16..18].copy_from_slice(&e_type.to_le_bytes());
    buf[18..20].copy_from_slice(&machine.to_le_bytes());
    buf[20..24].copy_from_slice(&1u32.to_le_bytes());
    buf[24..32].copy_from_slice(&entry.to_le_bytes());
    buf[32..40].copy_from_slice(&(phoff as u64).to_le_bytes());
    buf[52..54].copy_from_slice(&(ehdr_size as u16).to_le_bytes());
    buf[54..56].copy_from_slice(&(phentsize as u16).to_le_bytes());
    buf[56..58].copy_from_slice(&(phdrs.len() as u16).to_le_bytes());

    for (i, &(p_type, p_flags, rel_off, vaddr, paddr, filesz, memsz)) in phdrs.iter().enumerate() {
        let off = phoff + i * phentsize;
        let abs_off = if p_type == PT_LOAD {
            data_start as u64 + rel_off
        } else {
            rel_off
        };
        buf[off..off + 4].copy_from_slice(&p_type.to_le_bytes());
        buf[off + 4..off + 8].copy_from_slice(&p_flags.to_le_bytes());
        buf[off + 8..off + 16].copy_from_slice(&abs_off.to_le_bytes());
        buf[off + 16..off + 24].copy_from_slice(&vaddr.to_le_bytes());
        buf[off + 24..off + 32].copy_from_slice(&paddr.to_le_bytes());
        buf[off + 32..off + 40].copy_from_slice(&filesz.to_le_bytes());
        buf[off + 40..off + 48].copy_from_slice(&memsz.to_le_bytes());
        buf[off + 48..off + 56].copy_from_slice(&0x1000u64.to_le_bytes());
    }

    buf[data_start..].copy_from_slice(payload);
    buf
}

#[test]
fn rejects_truncated_and_bad_magic() {
    assert_eq!(parse_elf64(&[0x7f, b'E', b'L']), Err(ElfError::TooShort));
    let mut bad = make_elf(2, 1, 1, 2, 0x3e, 0x1000, &[], &[]);
    bad[0] = 0x00;
    assert_eq!(parse_elf64(&bad), Err(ElfError::BadMagic));
}

#[test]
fn rejects_wrong_class_endian_type_machine() {
    let e32 = make_elf(1, 1, 1, 2, 0x3e, 0x1000, &[], &[]);
    assert_eq!(parse_elf64(&e32), Err(ElfError::Not64Bit));

    let be = make_elf(2, 2, 1, 2, 0x3e, 0x1000, &[], &[]);
    assert_eq!(parse_elf64(&be), Err(ElfError::NotLittleEndian));

    let ver = make_elf(2, 1, 2, 2, 0x3e, 0x1000, &[], &[]);
    assert_eq!(parse_elf64(&ver), Err(ElfError::BadVersion));

    let dyn_obj = make_elf(2, 1, 1, 3, 0x3e, 0x1000, &[], &[]);
    assert_eq!(parse_elf64(&dyn_obj), Err(ElfError::NotExecutable));

    let arm = make_elf(2, 1, 1, 2, 0xb7, 0x1000, &[], &[]);
    assert_eq!(parse_elf64(&arm), Err(ElfError::BadMachine));
}

#[test]
fn parses_valid_elf64_with_two_load_segments() {
    let payload = [0x90u8, 0xf4, 0xaa, 0xbb, 0xcc, 0xdd];
    let phdrs = [
        (0x6474_e551, 0x6, 0, 0, 0, 0, 0), // PT_GNU_STACK (ignored)
        (PT_LOAD, PF_R | PF_X, 0, 0x1000, 0x1000, 2, 2),
        (PT_LOAD, PF_R | PF_W, 2, 0x2000, 0x2000, 4, 16),
    ];
    let img = make_elf(2, 1, 1, 2, 0x3e, 0x1000, &phdrs, &payload);
    let info = parse_elf64(&img).expect("valid elf64");
    assert_eq!(info.entry, 0x1000);
    assert_eq!(info.count, 2);
    assert_eq!(info.segments[0].paddr, 0x1000);
    assert_eq!(info.segments[0].filesz, 2);
    assert_eq!(info.segments[0].memsz, 2);
    assert_eq!(info.segments[1].paddr, 0x2000);
    assert_eq!(info.segments[1].filesz, 4);
    assert_eq!(info.segments[1].memsz, 16);
}

#[test]
fn rejects_filesz_greater_than_memsz_and_oob() {
    let payload = [1u8; 8];
    let bad_sz = [(PT_LOAD, PF_R, 0, 0x1000, 0x1000, 8, 4)];
    let img1 = make_elf(2, 1, 1, 2, 0x3e, 0x1000, &bad_sz, &payload);
    assert_eq!(parse_elf64(&img1), Err(ElfError::InvalidSegment));

    let zero_mem = [(PT_LOAD, PF_R, 0, 0x1000, 0x1000, 0, 0)];
    let img2 = make_elf(2, 1, 1, 2, 0x3e, 0x1000, &zero_mem, &payload);
    assert_eq!(parse_elf64(&img2), Err(ElfError::ZeroMemSize));

    let oob = [(PT_LOAD, PF_R, 0, 0x1000, 0x1000, 64, 64)];
    let img3 = make_elf(2, 1, 1, 2, 0x3e, 0x1000, &oob, &payload);
    assert_eq!(parse_elf64(&img3), Err(ElfError::OutOfBounds));
}

#[test]
fn rejects_too_many_load_segments() {
    assert_eq!(MAX_SEGMENTS, 8);
    let payload = [0x90u8; 16];
    let mut phdrs = Vec::new();
    for i in 0..9u64 {
        phdrs.push((
            PT_LOAD,
            PF_R,
            i,
            0x1000 + i * 0x1000,
            0x1000 + i * 0x1000,
            1,
            1,
        ));
    }
    let img = make_elf(2, 1, 1, 2, 0x3e, 0x1000, &phdrs, &payload);
    assert_eq!(parse_elf64(&img), Err(ElfError::TooManySegments));
}

struct VecSink {
    mem: Vec<u8>,
}

impl ImageSink for VecSink {
    fn write(&mut self, gpa: u64, data: &[u8]) -> Result<(), ()> {
        let start = gpa as usize;
        let end = start.checked_add(data.len()).ok_or(())?;
        if end > self.mem.len() {
            return Err(());
        }
        self.mem[start..end].copy_from_slice(data);
        Ok(())
    }

    fn zero(&mut self, gpa: u64, len: usize) -> Result<(), ()> {
        let start = gpa as usize;
        let end = start.checked_add(len).ok_or(())?;
        if end > self.mem.len() {
            return Err(());
        }
        self.mem[start..end].fill(0);
        Ok(())
    }
}

#[test]
fn load_writes_bytes_and_zeros_bss() {
    let payload = [0x48u8, 0xc7, 0xc0, 0x01, 0xde, 0xad, 0xbe, 0xef];
    let phdrs = [
        (PT_LOAD, PF_R | PF_X, 0, 0x1000, 0x1000, 4, 4),
        (PT_LOAD, PF_R | PF_W, 4, 0x2000, 0x2000, 4, 12),
    ];
    let img = make_elf(2, 1, 1, 2, 0x3e, 0x1000, &phdrs, &payload);
    let mut sink = VecSink {
        mem: vec![0xffu8; 0x4000],
    };
    let entry = load_elf64(&img, &mut sink).expect("load_elf64");
    assert_eq!(entry, 0x1000);
    assert_eq!(&sink.mem[0x1000..0x1004], &[0x48, 0xc7, 0xc0, 0x01]);
    assert_eq!(&sink.mem[0x2000..0x2004], &[0xde, 0xad, 0xbe, 0xef]);
    assert_eq!(&sink.mem[0x2004..0x200c], &[0x00; 8]);
}
