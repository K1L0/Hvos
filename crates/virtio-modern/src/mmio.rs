//! x86-64 decoder for the `mov`/`movzx` forms a guest uses to touch an MMIO register
//! (Linux `readb/readw/readl/writeb/writew/writel`). The faulting address comes from the
//! `#NPF`, so only the operand, its width and the instruction length are decoded.

/// What the instruction does with its register operand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Memory -> register. `zext`: movzx (whole register zeroed above the access width).
    Load { reg: u8, zext: bool, high8: bool },
    /// Register -> memory.
    Store { reg: u8, high8: bool },
    /// Immediate -> memory.
    StoreImm { imm: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Insn {
    pub access: Access,
    /// Memory access width in bytes (1, 2 or 4).
    pub size: u8,
    /// Instruction length in bytes.
    pub len: u8,
}

impl Insn {
    /// New register value after loading `v` (already `size` bytes wide) into `old`.
    pub fn apply_load(&self, old: u64, v: u32) -> u64 {
        let Access::Load { zext, high8, .. } = self.access else {
            return old;
        };
        match self.size {
            4 => v as u64, // 32-bit writes zero the upper half
            _ if zext => v as u64,
            2 => (old & !0xFFFF) | (v as u64 & 0xFFFF),
            _ if high8 => (old & !0xFF00) | ((v as u64 & 0xFF) << 8),
            _ => (old & !0xFF) | (v as u64 & 0xFF),
        }
    }

    /// Value stored to memory given the current register value.
    pub fn store_value(&self, regval: u64) -> u32 {
        match self.access {
            Access::StoreImm { imm } => imm,
            Access::Store { high8, .. } => {
                let v = if high8 { regval >> 8 } else { regval };
                match self.size {
                    1 => v as u8 as u32,
                    2 => v as u16 as u32,
                    _ => v as u32,
                }
            }
            Access::Load { .. } => 0,
        }
    }
}

/// Decode the instruction at the start of `b`. `None` for anything that is not one of
/// 88/89/8A/8B/C6 /0/C7 /0 (optionally `66` and REX prefixed) or `0F B6/B7`, for register
/// operands and for 64-bit accesses.
pub fn decode(b: &[u8]) -> Option<Insn> {
    let mut i = 0;
    let mut opsize16 = false;
    if *b.first()? == 0x66 {
        opsize16 = true;
        i = 1;
    }
    let mut rex = 0u8;
    if (0x40..=0x4F).contains(b.get(i)?) {
        rex = b[i];
        i += 1;
    }
    if rex & 8 != 0 {
        return None; // 64-bit access
    }
    let mut opc = *b.get(i)?;
    i += 1;
    let mut two_byte = false;
    if opc == 0x0F {
        two_byte = true;
        opc = *b.get(i)?;
        i += 1;
    }
    let modrm = *b.get(i)?;
    i += 1;
    let md = modrm >> 6;
    let reg_full = ((modrm >> 3) & 7) | ((rex & 4) << 1);
    let rm = modrm & 7;
    if md == 3 {
        return None; // register operand: not a memory access
    }
    let mut disp = match md {
        1 => 1,
        2 => 4,
        _ => 0,
    };
    if rm == 4 {
        let sib = *b.get(i)?;
        i += 1;
        if md == 0 && sib & 7 == 5 {
            disp = 4;
        }
    } else if md == 0 && rm == 5 {
        disp = 4; // RIP-relative disp32
    }
    i += disp;
    let word = if opsize16 { 2 } else { 4 };
    // Byte registers 4..7 without any REX prefix are AH/CH/DH/BH.
    let high8 = rex == 0 && (4..8).contains(&reg_full);
    let (access, size) = if two_byte {
        match opc {
            0xB6 => (
                Access::Load {
                    reg: reg_full,
                    zext: true,
                    high8: false,
                },
                1,
            ),
            0xB7 => (
                Access::Load {
                    reg: reg_full,
                    zext: true,
                    high8: false,
                },
                2,
            ),
            _ => return None,
        }
    } else {
        match opc {
            0x88 => (
                Access::Store {
                    reg: if high8 { reg_full - 4 } else { reg_full },
                    high8,
                },
                1,
            ),
            0x89 => (
                Access::Store {
                    reg: reg_full,
                    high8: false,
                },
                word,
            ),
            0x8A => (
                Access::Load {
                    reg: if high8 { reg_full - 4 } else { reg_full },
                    zext: false,
                    high8,
                },
                1,
            ),
            0x8B => (
                Access::Load {
                    reg: reg_full,
                    zext: false,
                    high8: false,
                },
                word,
            ),
            0xC6 if modrm & 0x38 == 0 => {
                let imm = *b.get(i)? as u32;
                i += 1;
                (Access::StoreImm { imm }, 1)
            }
            0xC7 if modrm & 0x38 == 0 => {
                let imm = if opsize16 {
                    let v = u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32;
                    i += 2;
                    v
                } else {
                    let v = u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?);
                    i += 4;
                    v
                };
                (Access::StoreImm { imm }, word)
            }
            _ => return None,
        }
    };
    if i > b.len() {
        return None;
    }
    Some(Insn {
        access,
        size,
        len: i as u8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dword_load_store() {
        // mov eax, [rdi+0x10] ; mov [rdi], r9d ; mov dword [rdi], 0x12345678
        let i = decode(&[0x8B, 0x47, 0x10]).unwrap();
        assert_eq!((i.size, i.len), (4, 3));
        assert_eq!(
            i.access,
            Access::Load {
                reg: 0,
                zext: false,
                high8: false
            }
        );
        let i = decode(&[0x44, 0x89, 0x0F]).unwrap();
        assert_eq!(
            i.access,
            Access::Store {
                reg: 9,
                high8: false
            }
        );
        assert_eq!(i.len, 3);
        let i = decode(&[0xC7, 0x07, 0x78, 0x56, 0x34, 0x12]).unwrap();
        assert_eq!(i.access, Access::StoreImm { imm: 0x1234_5678 });
        assert_eq!(i.len, 6);
    }

    #[test]
    fn byte_and_word_forms() {
        // movzx eax, byte [rdi] ; movzx ecx, word [rdi+2]
        let i = decode(&[0x0F, 0xB6, 0x07]).unwrap();
        assert_eq!((i.size, i.len), (1, 3));
        assert_eq!(i.apply_load(0xFFFF_FFFF_FFFF_FFFF, 0x80), 0x80);
        let i = decode(&[0x0F, 0xB7, 0x4F, 0x02]).unwrap();
        assert_eq!((i.size, i.len), (2, 4));
        assert_eq!(
            i.access,
            Access::Load {
                reg: 1,
                zext: true,
                high8: false
            }
        );
        // mov al, [rdi] keeps the upper bits; mov ah, [rdi] writes bits 15:8
        let i = decode(&[0x8A, 0x07]).unwrap();
        assert_eq!(i.apply_load(0x1122_3344, 0xAB), 0x1122_33AB);
        let i = decode(&[0x8A, 0x27]).unwrap();
        assert_eq!(
            i.access,
            Access::Load {
                reg: 0,
                zext: false,
                high8: true
            }
        );
        assert_eq!(i.apply_load(0x1122_3344, 0xAB), 0x1122_AB44);
        // mov dil, [rax] needs a REX prefix and is register 7 (not BH)
        let i = decode(&[0x40, 0x8A, 0x38]).unwrap();
        assert_eq!(
            i.access,
            Access::Load {
                reg: 7,
                zext: false,
                high8: false
            }
        );
        // 66 8B 07: mov ax, [rdi]
        let i = decode(&[0x66, 0x8B, 0x07]).unwrap();
        assert_eq!(i.size, 2);
        assert_eq!(i.apply_load(0xFFFF_0000, 0x1234), 0xFFFF_1234);
        // 88 /r: mov [rdi], cl ; 66 89: mov [rdi], dx
        let i = decode(&[0x88, 0x0F]).unwrap();
        assert_eq!(i.store_value(0x1234_5678), 0x78);
        let i = decode(&[0x66, 0x89, 0x17]).unwrap();
        assert_eq!(i.store_value(0xAABB_CCDD), 0xCCDD);
        // mov byte [rdi], 7 ; mov word [rdi], 0x1234
        let i = decode(&[0xC6, 0x07, 0x07]).unwrap();
        assert_eq!((i.store_value(0), i.len), (7, 3));
        let i = decode(&[0x66, 0xC7, 0x07, 0x34, 0x12]).unwrap();
        assert_eq!((i.size, i.store_value(0), i.len), (2, 0x1234, 5));
    }

    #[test]
    fn displacement_forms() {
        // mov eax, [rip+disp32] ; mov eax, [rsp+8] (SIB) ; mov eax, [disp32 via SIB base=5]
        assert_eq!(decode(&[0x8B, 0x05, 1, 2, 3, 4]).unwrap().len, 6);
        assert_eq!(decode(&[0x8B, 0x44, 0x24, 0x08]).unwrap().len, 4);
        assert_eq!(decode(&[0x8B, 0x04, 0x25, 1, 2, 3, 4]).unwrap().len, 7);
        assert_eq!(decode(&[0x8B, 0x87, 1, 2, 3, 4]).unwrap().len, 6);
    }

    #[test]
    fn rejects_the_rest() {
        assert!(decode(&[0x8B, 0xC0]).is_none()); // register operand
        assert!(decode(&[0x48, 0x8B, 0x07]).is_none()); // 64-bit
        assert!(decode(&[0x0F, 0xB8, 0x07]).is_none());
        assert!(decode(&[0xFF, 0x07]).is_none());
        assert!(decode(&[0x8B]).is_none()); // truncated
        assert!(decode(&[0xC7, 0x07, 1, 2]).is_none());
        assert!(decode(&[]).is_none());
    }
}
