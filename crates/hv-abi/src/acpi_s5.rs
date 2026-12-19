//! Pure `#![no_std]` ACPI FADT (`FACP`) and DSDT/SSDT AML `\_S5_` sleep-state parser.
//!
//! Shared between `arch-x86_64` (bare-metal + QEMU ACPI S5 soft-off poweroff) and host unit tests.

/// Parsed FADT power-management fields required to enter ACPI `S5` soft-off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FadtPowerFields {
    /// Physical address of the DSDT (`X_DSDT` preferred over 32-bit `DSDT` when non-zero).
    pub dsdt_phys: u64,
    /// `PM1a_CNT_BLK` I/O port address (System I/O).
    pub pm1a_cnt_blk: u16,
    /// `PM1b_CNT_BLK` I/O port address (`0` if absent).
    pub pm1b_cnt_blk: u16,
    /// `SMI_CMD` I/O port address (`0` if absent).
    pub smi_cmd: u16,
    /// Value written to `SMI_CMD` to enable ACPI mode (`SCI_EN`).
    pub acpi_enable: u8,
}

/// Complete ACPI `S5` soft-off parameters extracted from FADT + DSDT/SSDT AML.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AcpiS5Info {
    /// `PM1a_CNT_BLK` I/O port address.
    pub pm1a_cnt_blk: u16,
    /// `PM1b_CNT_BLK` I/O port address (`0` if unused).
    pub pm1b_cnt_blk: u16,
    /// `SMI_CMD` I/O port address (`0` if unused).
    pub smi_cmd: u16,
    /// Value to write to `SMI_CMD` if `SCI_EN` (bit 0 of `PM1a_CNT`) is clear.
    pub acpi_enable: u8,
    /// 3-bit `SLP_TYPa` value extracted from `\_S5_` package element 0.
    pub slp_typa: u8,
    /// 3-bit `SLP_TYPb` value extracted from `\_S5_` package element 1.
    pub slp_typb: u8,
    /// True when both `PM1a_CNT_BLK != 0` and `\_S5_` were validly parsed.
    pub valid: bool,
}

/// Bit 0 of `PM1a_CNT`: ACPI SCI enabled.
pub const PM1_CNT_SCI_EN: u16 = 1 << 0;
/// Bit 13 of `PM1a_CNT` / `PM1b_CNT`: Sleep Enable (`SLP_EN`).
pub const PM1_CNT_SLP_EN: u16 = 1 << 13;

/// Compute the 16-bit `PM1x_CNT` value `(SLP_TYP << 10) | SLP_EN` for entering S5.
#[inline]
pub const fn pm1_cnt_sleep_val(slp_typ: u8) -> u16 {
    (((slp_typ as u16) & 0x7) << 10) | PM1_CNT_SLP_EN
}

fn read_le_u16(b: &[u8], off: usize) -> Option<u16> {
    let slice = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_le_u32(b: &[u8], off: usize) -> Option<u32> {
    let slice = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_le_u64(b: &[u8], off: usize) -> Option<u64> {
    let slice = b.get(off..off + 8)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

/// Parse an ACPI FADT (`FACP`) table byte slice into [`FadtPowerFields`].
///
/// Honors ACPI 2.0+ `X_DSDT` (offset 140) and `X_PM1a_CNT_BLK` / `X_PM1b_CNT_BLK` System I/O
/// Generic Address Structures (offsets 172 and 184) when present and non-zero, falling back to
/// the legacy 32-bit FADT fields (`DSDT` @ 40, `PM1a_CNT_BLK` @ 64, `PM1b_CNT_BLK` @ 68).
pub fn parse_fadt(fadt: &[u8]) -> Option<FadtPowerFields> {
    if fadt.len() < 72 || &fadt[0..4] != b"FACP" {
        return None;
    }
    let dsdt32 = read_le_u32(fadt, 40)? as u64;
    let smi_cmd32 = read_le_u32(fadt, 48)?;
    let acpi_enable = *fadt.get(52)?;
    let pm1a32 = read_le_u32(fadt, 64)?;
    let pm1b32 = read_le_u32(fadt, 68)?;

    let x_dsdt = if fadt.len() >= 148 {
        read_le_u64(fadt, 140).unwrap_or(0)
    } else {
        0
    };
    let dsdt_phys = if x_dsdt != 0 { x_dsdt } else { dsdt32 };

    // ACPI 2.0+ Generic Address Structure: +0 address_space_id (1 = System I/O), +4 address (u64).
    let mut pm1a = if pm1a32 <= 0xFFFF { pm1a32 as u16 } else { 0 };
    if fadt.len() >= 184 {
        let space = fadt[172];
        let addr = read_le_u64(fadt, 176).unwrap_or(0);
        if space == 1 && addr != 0 && addr <= 0xFFFF {
            pm1a = addr as u16;
        }
    }

    let mut pm1b = if pm1b32 <= 0xFFFF { pm1b32 as u16 } else { 0 };
    if fadt.len() >= 196 {
        let space = fadt[184];
        let addr = read_le_u64(fadt, 188).unwrap_or(0);
        if space == 1 && addr != 0 && addr <= 0xFFFF {
            pm1b = addr as u16;
        }
    }

    let smi_cmd = if smi_cmd32 <= 0xFFFF {
        smi_cmd32 as u16
    } else {
        0
    };

    Some(FadtPowerFields {
        dsdt_phys,
        pm1a_cnt_blk: pm1a,
        pm1b_cnt_blk: pm1b,
        smi_cmd,
        acpi_enable,
    })
}

/// Decode one AML integer object (`ZeroOp`, `OneOp`, `BytePrefix`, `WordPrefix`, `DwordPrefix`,
/// or `QWordPrefix`) and advance `idx`. Returns the low 8 bits (sufficient for 3-bit `SLP_TYP`).
fn decode_aml_int(aml: &[u8], idx: &mut usize) -> Option<u8> {
    let op = *aml.get(*idx)?;
    *idx += 1;
    match op {
        0x00 => Some(0), // ZeroOp
        0x01 => Some(1), // OneOp
        0x0A => {
            // BytePrefix
            let v = *aml.get(*idx)?;
            *idx += 1;
            Some(v)
        }
        0x0B => {
            // WordPrefix
            let v = read_le_u16(aml, *idx)?;
            *idx += 2;
            Some(v as u8)
        }
        0x0C => {
            // DwordPrefix
            let v = read_le_u32(aml, *idx)?;
            *idx += 4;
            Some(v as u8)
        }
        0x0E => {
            // QWordPrefix
            let v = read_le_u64(aml, *idx)?;
            *idx += 8;
            Some(v as u8)
        }
        _ => None,
    }
}

/// Scan an ACPI DSDT or SSDT AML bytecode buffer for `Name(\_S5_, Package(...) { SLP_TYPa, SLP_TYPb, ... })`
/// and return `(SLP_TYPa, SLP_TYPb)` masked to 3 bits (`0..=7`).
///
/// Validates both the preceding `NameOp` (`0x08` or `0x08 0x5C`) and the following `PackageOp`
/// (`0x12`) so references to `_S5_` inside methods or strings are never misidentified.
pub fn parse_s5_from_aml(aml: &[u8]) -> Option<(u8, u8)> {
    if aml.len() < 8 {
        return None;
    }
    let mut pos = 0usize;
    while pos + 7 <= aml.len() {
        if &aml[pos..pos + 4] == b"_S5_" {
            let valid_name_op = (pos >= 1 && aml[pos - 1] == 0x08)
                || (pos >= 2 && aml[pos - 1] == 0x5C && aml[pos - 2] == 0x08);
            if valid_name_op && aml[pos + 4] == 0x12 {
                // Skip PackageOp (0x12) and decode AML PkgLength (1..=4 bytes).
                let pkg_lead = aml[pos + 5];
                let extra_len_bytes = (pkg_lead >> 6) as usize;
                let mut idx = pos + 6 + extra_len_bytes;
                if let Some(&num_elements) = aml.get(idx)
                    && num_elements >= 1
                {
                    idx += 1;
                    if let Some(slp_a) = decode_aml_int(aml, &mut idx) {
                        let slp_b = if num_elements >= 2 {
                            decode_aml_int(aml, &mut idx).unwrap_or(slp_a)
                        } else {
                            slp_a
                        };
                        return Some((slp_a & 0x7, slp_b & 0x7));
                    }
                }
            }
        }
        pos += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_qemu_and_bare_metal_s5_aml() {
        // QEMU PIIX4/Q35 style: Name(_S5_, Package(4) { Zero, Zero, Zero, Zero })
        let qemu_aml = [
            0x10, 0x20, 0x5C, 0x5F, 0x53, 0x42, 0x5F, // Scope(\_SB_) noise
            0x08, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x04, 0x00, 0x00, 0x00, 0x00,
        ];
        assert_eq!(parse_s5_from_aml(&qemu_aml), Some((0, 0)));
        assert_eq!(pm1_cnt_sleep_val(0), 0x2000);

        // Bare-metal AMD/UEFI style: Name(\_S5_, Package(4) { 0x05, 0x05, Zero, Zero })
        let amd_aml = [
            // False reference inside a method (not preceded by NameOp 0x08):
            0x5C, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x02, 0x0A, 0x07, 0x0A, 0x07,
            // Real definition with RootChar '\' (0x5C) and BytePrefix (0x0A):
            0x08, 0x5C, b'_', b'S', b'5', b'_', 0x12, 0x08, 0x04, 0x0A, 0x05, 0x0A, 0x05, 0x00,
            0x00,
        ];
        assert_eq!(parse_s5_from_aml(&amd_aml), Some((5, 5)));
        assert_eq!(pm1_cnt_sleep_val(5), (5 << 10) | (1 << 13));
    }

    #[test]
    fn parse_s5_multibyte_pkglen_and_word_dword_ints() {
        // 2-byte PkgLength (lead byte top two bits = 0b01 -> 1 extra byte) + WordPrefix + OneOp
        let aml = [
            0x08, b'_', b'S', b'5', b'_', 0x12, 0x42, 0x01, 0x02, 0x0B, 0x03, 0x00, 0x01,
        ];
        assert_eq!(parse_s5_from_aml(&aml), Some((3, 1)));

        // DwordPrefix + single-element package (slp_typb mirrors slp_typa)
        let aml_single = [
            0x08, b'_', b'S', b'5', b'_', 0x12, 0x07, 0x01, 0x0C, 0x04, 0x00, 0x00, 0x00,
        ];
        assert_eq!(parse_s5_from_aml(&aml_single), Some((4, 4)));

        // Missing or malformed package returns None
        let bad = [0x08, b'_', b'S', b'5', b'_', 0x0A, 0x05];
        assert_eq!(parse_s5_from_aml(&bad), None);
    }

    #[test]
    fn parse_fadt_v1_and_v2_gas() {
        let mut fadt = [0u8; 244];
        fadt[0..4].copy_from_slice(b"FACP");
        fadt[40..44].copy_from_slice(&0x7FFF_0000u32.to_le_bytes()); // DSDT
        fadt[48..52].copy_from_slice(&0x00B2u32.to_le_bytes()); // SMI_CMD
        fadt[52] = 0xF1; // ACPI_ENABLE
        fadt[64..68].copy_from_slice(&0x0604u32.to_le_bytes()); // PM1a_CNT_BLK
        fadt[68..72].copy_from_slice(&0x0000u32.to_le_bytes()); // PM1b_CNT_BLK

        let v1 = parse_fadt(&fadt[..116]).expect("v1 FADT");
        assert_eq!(v1.dsdt_phys, 0x7FFF_0000);
        assert_eq!(v1.smi_cmd, 0x00B2);
        assert_eq!(v1.acpi_enable, 0xF1);
        assert_eq!(v1.pm1a_cnt_blk, 0x0604);
        assert_eq!(v1.pm1b_cnt_blk, 0);

        // ACPI 2.0+ overrides via X_DSDT and X_PM1a_CNT_BLK / X_PM1b_CNT_BLK (System I/O).
        fadt[140..148].copy_from_slice(&0x0000_0001_2345_0000u64.to_le_bytes());
        fadt[172] = 1; // System I/O
        fadt[176..184].copy_from_slice(&0x0404u64.to_le_bytes());
        fadt[184] = 1; // System I/O
        fadt[188..196].copy_from_slice(&0x0408u64.to_le_bytes());

        let v2 = parse_fadt(&fadt).expect("v2 FADT");
        assert_eq!(v2.dsdt_phys, 0x0000_0001_2345_0000);
        assert_eq!(v2.pm1a_cnt_blk, 0x0404);
        assert_eq!(v2.pm1b_cnt_blk, 0x0408);

        // Wrong signature rejected.
        fadt[0..4].copy_from_slice(b"APIC");
        assert_eq!(parse_fadt(&fadt), None);
    }
}
