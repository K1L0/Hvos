//! Pure `#![no_std]` zero-`alloc` AHCI / SATA protocol helpers (ATA IDENTIFY decoder,
//! H2D Register FIS builder, persistent disk signature header builder/verifier, and target matcher).
//!
//! Shared between the bare-metal polling AHCI kernel driver (`crates/kernel/src/ahci.rs`) and
//! host unit tests (`cargo test -p virtio-modern`).

/// ATA command opcodes used by the minimal polling AHCI driver.
pub const ATA_CMD_READ_DMA_EXT: u8 = 0x25;
pub const ATA_CMD_WRITE_DMA_EXT: u8 = 0x35;
pub const ATA_CMD_FLUSH_CACHE_EXT: u8 = 0xEA;
pub const ATA_CMD_IDENTIFY: u8 = 0xEC;

/// FIS type: Register Host-to-Device (20 bytes = 5 dwords).
pub const FIS_TYPE_REG_H2D: u8 = 0x27;

/// AHCI signature for a standard SATA ATA disk (`PxSIG`).
pub const SATA_SIG_ATA: u32 = 0x0000_0101;
/// AHCI signature for a SATAPI optical device (`PxSIG`).
pub const SATA_SIG_ATAPI: u32 = 0xEB14_0101;

/// 8-byte persistent disk signature magic written at LBA 0 by `ahci-format-hvos --confirm`.
pub const HVOS_AHCI_MAGIC: [u8; 8] = *b"HVOSAHCI";
/// Legacy NVMe signature magic also recognized as a valid hvOS persistent disk header.
pub const HVOS_NVME_MAGIC: [u8; 8] = *b"HVOSNVME";

/// Decoded fields from a 512-byte ATA `IDENTIFY DEVICE` response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdentifyInfo {
    /// Trimmed ASCII model string (e.g. `"ST500LM000-1EJ162"` or `"QEMU HARDDISK"`).
    pub model: [u8; 40],
    pub model_len: u8,
    /// Trimmed ASCII serial string.
    pub serial: [u8; 20],
    pub serial_len: u8,
    /// Total addressable 512-byte sectors (48-bit LBA when supported, else 28-bit LBA).
    pub sectors: u64,
    /// True when 48-bit LBA addressing (word 83 bit 10) is supported.
    pub lba48: bool,
    /// Logical sector size in bytes (typically 512).
    pub logical_sector_bytes: u32,
}

impl IdentifyInfo {
    pub fn model_str(&self) -> &str {
        core::str::from_utf8(&self.model[..usize::from(self.model_len)]).unwrap_or("")
    }

    pub fn serial_str(&self) -> &str {
        core::str::from_utf8(&self.serial[..usize::from(self.serial_len)]).unwrap_or("")
    }
}

/// Extract a byte-swapped ATA IDENTIFY ASCII string from `src` (length must be even and <= `N`),
/// trimming leading and trailing spaces/NULs and sanitizing non-printable bytes.
fn decode_ata_string<const N: usize>(src: &[u8]) -> ([u8; N], u8) {
    let mut raw = [0u8; N];
    let pairs = (src.len() / 2).min(N / 2);
    for i in 0..pairs {
        let hi = src[i * 2 + 1];
        let lo = src[i * 2];
        raw[i * 2] = if (0x20..=0x7E).contains(&hi) {
            hi
        } else {
            b' '
        };
        raw[i * 2 + 1] = if (0x20..=0x7E).contains(&lo) {
            lo
        } else {
            b' '
        };
    }
    let total = pairs * 2;
    let start = raw[..total]
        .iter()
        .position(|&b| b != b' ' && b != 0)
        .unwrap_or(total);
    let end = raw[start..total]
        .iter()
        .rposition(|&b| b != b' ' && b != 0)
        .map(|p| start + p + 1)
        .unwrap_or(start);
    let mut out = [0u8; N];
    let len = end - start;
    out[..len].copy_from_slice(&raw[start..end]);
    (out, len as u8)
}

fn read_u16_word(buf: &[u8; 512], word: usize) -> u16 {
    let off = word * 2;
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

/// Decode a 512-byte ATA `IDENTIFY DEVICE` (`0xEC`) response buffer.
pub fn parse_identify_device(buf: &[u8; 512]) -> IdentifyInfo {
    // Words 10..20 (bytes 20..40): Serial number (20 ASCII chars, word-swapped).
    let (serial, serial_len) = decode_ata_string::<20>(&buf[20..40]);
    // Words 27..47 (bytes 54..94): Model number (40 ASCII chars, word-swapped).
    let (model, model_len) = decode_ata_string::<40>(&buf[54..94]);

    let w83 = read_u16_word(buf, 83);
    let lba48 = (w83 & (1 << 10)) != 0;

    let sectors_lba28 = u32::from_le_bytes([buf[120], buf[121], buf[122], buf[123]]) as u64;
    let sectors_lba48 = u64::from_le_bytes([
        buf[200], buf[201], buf[202], buf[203], buf[204], buf[205], buf[206], buf[207],
    ]);
    let sectors = if lba48 && sectors_lba48 != 0 {
        sectors_lba48
    } else {
        sectors_lba28
    };

    // Word 106: bit 14 == 1 && bit 15 == 0 means valid; bit 12 == 1 means logical sector > 512B
    // (size in 16-bit words at words 117..118).
    let w106 = read_u16_word(buf, 106);
    let logical_sector_bytes = if (w106 & 0xC000) == 0x4000 && (w106 & (1 << 12)) != 0 {
        let words = u32::from_le_bytes([buf[234], buf[235], buf[236], buf[237]]);
        words.saturating_mul(2).max(512)
    } else {
        512
    };

    IdentifyInfo {
        model,
        model_len,
        serial,
        serial_len,
        sectors,
        lba48,
        logical_sector_bytes,
    }
}

/// Build a 20-byte SATA Register Host-to-Device (`0x27`) FIS for command execution (`C = 1`).
///
/// For `READ DMA EXT` (`0x25`) and `WRITE DMA EXT` (`0x35`), pass `device = 0x40` (LBA mode)
/// and a 48-bit `lba` + `sector_count`. For `IDENTIFY` (`0xEC`) and `FLUSH CACHE EXT` (`0xEA`),
/// pass `lba = 0`, `sector_count = 0`, `device = 0`.
pub const fn build_fis_h2d_reg(cmd: u8, lba: u64, sector_count: u16, device: u8) -> [u8; 20] {
    [
        FIS_TYPE_REG_H2D,            // 0: FIS Type = 0x27
        0x80,                        // 1: C = 1 (Command), PM Port = 0
        cmd,                         // 2: ATA Command
        0,                           // 3: Features (7:0)
        (lba & 0xFF) as u8,          // 4: LBA (7:0)
        ((lba >> 8) & 0xFF) as u8,   // 5: LBA (15:8)
        ((lba >> 16) & 0xFF) as u8,  // 6: LBA (23:16)
        device,                      // 7: Device (0x40 = LBA mode for DMA EXT)
        ((lba >> 24) & 0xFF) as u8,  // 8: LBA (31:24)
        ((lba >> 32) & 0xFF) as u8,  // 9: LBA (39:32)
        ((lba >> 40) & 0xFF) as u8,  // 10: LBA (47:40)
        0,                           // 11: Features (15:8)
        (sector_count & 0xFF) as u8, // 12: Count (7:0)
        (sector_count >> 8) as u8,   // 13: Count (15:8)
        0,                           // 14: ICC
        0,                           // 15: Control
        0,
        0,
        0,
        0, // 16..20: Reserved
    ]
}

/// Compute the 64-bit FNV-1a checksum over header bytes `0..24` (same layout as `nvme::format_hvos`).
pub const fn header_fnv1a(hdr_prefix: &[u8; 24]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0usize;
    while i < 24 {
        hash ^= hdr_prefix[i] as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    hash
}

/// Build the 512-byte hvOS persistent disk signature header for LBA 0.
pub fn build_hvos_disk_header(magic: &[u8; 8], sectors: u64) -> [u8; 512] {
    let mut hdr = [0u8; 512];
    hdr[0..8].copy_from_slice(magic);
    hdr[8..12].copy_from_slice(&1u32.to_le_bytes()); // format version 1
    hdr[12..16].copy_from_slice(&0u32.to_le_bytes()); // flags
    hdr[16..24].copy_from_slice(&sectors.to_le_bytes());
    let mut prefix = [0u8; 24];
    prefix.copy_from_slice(&hdr[0..24]);
    let hash = header_fnv1a(&prefix);
    hdr[24..32].copy_from_slice(&hash.to_le_bytes());
    hdr
}

/// Verify whether a 512-byte LBA 0 sector carries a valid hvOS AHCI (or NVMe) persistent disk
/// header with intact version and FNV-1a checksum.
pub fn verify_hvos_disk_header(lba0: &[u8; 512]) -> bool {
    let magic_ok = lba0[0..8] == HVOS_AHCI_MAGIC || lba0[0..8] == HVOS_NVME_MAGIC;
    if !magic_ok {
        return false;
    }
    let version = u32::from_le_bytes([lba0[8], lba0[9], lba0[10], lba0[11]]);
    if version != 1 {
        return false;
    }
    let sectors = u64::from_le_bytes([
        lba0[16], lba0[17], lba0[18], lba0[19], lba0[20], lba0[21], lba0[22], lba0[23],
    ]);
    if sectors == 0 {
        return false;
    }
    let mut prefix = [0u8; 24];
    prefix.copy_from_slice(&lba0[0..24]);
    let expected = header_fnv1a(&prefix);
    let stored = u64::from_le_bytes([
        lba0[24], lba0[25], lba0[26], lba0[27], lba0[28], lba0[29], lba0[30], lba0[31],
    ]);
    stored == expected
}

/// Check whether an AHCI target's `(actual_port, actual_model)` satisfies optional format guard
/// constraints `(expected_port, expected_model_substr)`.
///
/// - `expected_port == 0xFF` acts as a wildcard; any other value must match `actual_port` exactly.
/// - Empty `expected_model_substr` matches any non-empty `actual_model`; otherwise `actual_model`
///   must contain `expected_model_substr` (ASCII case-insensitive).
pub fn ahci_target_matches(
    actual_port: u8,
    actual_model: &str,
    expected_port: u8,
    expected_model_substr: &str,
) -> bool {
    if expected_port != 0xFF && expected_port != actual_port {
        return false;
    }
    if expected_model_substr.is_empty() {
        return !actual_model.is_empty();
    }
    let hay = actual_model.as_bytes();
    let needle = expected_model_substr.as_bytes();
    if needle.len() > hay.len() {
        return false;
    }
    hay.windows(needle.len()).any(|w| {
        w.iter()
            .zip(needle.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_ata_string(buf: &mut [u8], s: &str) {
        for b in buf.iter_mut() {
            *b = b' ';
        }
        let bytes = s.as_bytes();
        let pairs = buf.len() / 2;
        for i in 0..pairs {
            let c0 = *bytes.get(i * 2).unwrap_or(&b' ');
            let c1 = *bytes.get(i * 2 + 1).unwrap_or(&b' ');
            buf[i * 2] = c1;
            buf[i * 2 + 1] = c0;
        }
    }

    #[test]
    fn parse_identify_seagate_st500lm000_lba48() {
        let mut id = [0u8; 512];
        put_ata_string(&mut id[20..40], "W371ABCD");
        put_ata_string(&mut id[54..94], "ST500LM000-1EJ162");
        // Word 83 bit 10 = LBA48 supported.
        let w83: u16 = 1 << 10;
        id[83 * 2..83 * 2 + 2].copy_from_slice(&w83.to_le_bytes());
        // 500 GB / 465.76 GiB = 976_773_168 sectors.
        let sectors: u64 = 976_773_168;
        id[200..208].copy_from_slice(&sectors.to_le_bytes());

        let info = parse_identify_device(&id);
        assert_eq!(info.model_str(), "ST500LM000-1EJ162");
        assert_eq!(info.serial_str(), "W371ABCD");
        assert_eq!(info.sectors, 976_773_168);
        assert!(info.lba48);
        assert_eq!(info.logical_sector_bytes, 512);
    }

    #[test]
    fn parse_identify_lba28_fallback_and_4kn() {
        let mut id = [0u8; 512];
        put_ata_string(&mut id[20..40], "QM00001");
        put_ata_string(&mut id[54..94], "QEMU HARDDISK");
        // No LBA48 bit in word 83; populate LBA28 words 60..62.
        id[120..124].copy_from_slice(&131_072u32.to_le_bytes());
        // Word 106: bit 14 set (valid), bit 12 set (logical sector > 512B), words 117..118 = 2048 words (4096B).
        let w106: u16 = (1 << 14) | (1 << 12);
        id[106 * 2..106 * 2 + 2].copy_from_slice(&w106.to_le_bytes());
        id[234..238].copy_from_slice(&2048u32.to_le_bytes());

        let info = parse_identify_device(&id);
        assert_eq!(info.model_str(), "QEMU HARDDISK");
        assert_eq!(info.serial_str(), "QM00001");
        assert_eq!(info.sectors, 131_072);
        assert!(!info.lba48);
        assert_eq!(info.logical_sector_bytes, 4096);
    }

    #[test]
    fn fis_h2d_48bit_lba_encoding() {
        let lba: u64 = 0x0000_1234_5678_9ABC;
        let fis = build_fis_h2d_reg(ATA_CMD_READ_DMA_EXT, lba, 8, 0x40);
        assert_eq!(fis[0], FIS_TYPE_REG_H2D);
        assert_eq!(fis[1], 0x80);
        assert_eq!(fis[2], ATA_CMD_READ_DMA_EXT);
        assert_eq!(fis[4], 0xBC);
        assert_eq!(fis[5], 0x9A);
        assert_eq!(fis[6], 0x78);
        assert_eq!(fis[7], 0x40);
        assert_eq!(fis[8], 0x56);
        assert_eq!(fis[9], 0x34);
        assert_eq!(fis[10], 0x12);
        assert_eq!(fis[12], 8);
        assert_eq!(fis[13], 0);
    }

    #[test]
    fn disk_header_build_verify_and_tamper_detect() {
        let mut hdr = build_hvos_disk_header(&HVOS_AHCI_MAGIC, 976_773_168);
        assert!(verify_hvos_disk_header(&hdr));

        // Flip a byte in the sector count -> checksum must fail.
        hdr[16] ^= 0x01;
        assert!(!verify_hvos_disk_header(&hdr));

        // Zeroed sector must fail.
        assert!(!verify_hvos_disk_header(&[0u8; 512]));

        // NVMe magic header with valid checksum is also accepted.
        let nvme_hdr = build_hvos_disk_header(&HVOS_NVME_MAGIC, 65_536);
        assert!(verify_hvos_disk_header(&nvme_hdr));
    }

    #[test]
    fn target_matcher_enforces_port_and_model() {
        assert!(ahci_target_matches(0, "ST500LM000-1EJ162", 0, "ST500LM000"));
        assert!(ahci_target_matches(
            0,
            "ST500LM000-1EJ162",
            0xFF,
            "st500lm000"
        ));
        assert!(ahci_target_matches(2, "QEMU HARDDISK", 2, ""));
        assert!(!ahci_target_matches(
            0,
            "ST500LM000-1EJ162",
            1,
            "ST500LM000"
        ));
        assert!(!ahci_target_matches(0, "QEMU HARDDISK", 0, "ST500LM000"));
        assert!(!ahci_target_matches(0, "", 0, ""));
    }
}
