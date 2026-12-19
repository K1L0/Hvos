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

/// Non-overlapping diagnostic LBA for `host-ahci-probe --slot-write / --slot-verify` (strictly
/// clear of LBA `0` `HVOSAHCI`, LBAs `1..=16` `HVOSCAT1` A/B, LBAs `24..=25` probe scratch,
/// LBAs `2048..` `PersistDisk`, LBAs `40_000..=42_148` `PKGCACHE`, LBAs `43_000..55_288`
/// CoW/`/home` slices, and `CATALOG_POOL_START_LBA = 528_384`).
pub const AHCI_DIAG_SLOT_LBA: u64 = 32;
/// Fixed LBA start of the pre-formatted ext4 CoW upperdir slice (`43_000..47_096`, 2 MiB).
pub const COW_SLICE_START_LBA: u64 = 43_000;
/// Sector count of the CoW upperdir slice (`4096` sectors = 2 MiB).
pub const COW_SLICE_SECTORS: u64 = 4_096;
/// Fixed LBA start of the pre-formatted ext4 `/home` slice (`47_096..55_288`, 4 MiB).
pub const HOME_SLICE_START_LBA: u64 = 47_096;
/// Sector count of the `/home` slice (`8192` sectors = 4 MiB).
pub const HOME_SLICE_SECTORS: u64 = 8_192;
/// Byte offset of the ext4 superblock inside a filesystem image.
pub const EXT4_SUPERBLOCK_OFFSET: usize = 1024;
/// Byte offset of `s_magic` inside the ext4 superblock (`1024 + 56 = 1080`).
pub const EXT4_MAGIC_OFFSET_IN_SB: usize = 56;
/// Little-endian ext2/3/4 superblock magic (`0xEF53`).
pub const EXT4_SUPER_MAGIC: u16 = 0xEF53;

/// Verify that `buf` begins with an ext4 filesystem carrying superblock magic `0xEF53` at
/// offset `1024 + 56`.
pub fn verify_ext4_superblock(buf: &[u8]) -> bool {
    let off = EXT4_SUPERBLOCK_OFFSET + EXT4_MAGIC_OFFSET_IN_SB;
    if buf.len() < off + 2 {
        return false;
    }
    u16::from_le_bytes([buf[off], buf[off + 1]]) == EXT4_SUPER_MAGIC
}

/// Strictly validate a CoW or `/home` slice seeding range against the fixed `persist0` slice
/// windows (`43000..47096` and `47096..55288`), disk capacity, and `CATALOG_POOL_START_LBA`.
pub fn validate_slice_seed_range(
    dst_lba: u64,
    dst_sectors: u64,
    src_bytes: u64,
    disk_sectors: u64,
) -> Result<(), CatalogErr> {
    let valid_window = (dst_lba == COW_SLICE_START_LBA && dst_sectors == COW_SLICE_SECTORS)
        || (dst_lba == HOME_SLICE_START_LBA && dst_sectors == HOME_SLICE_SECTORS);
    if !valid_window {
        return Err(CatalogErr::OutOfBounds);
    }
    if src_bytes < 4096 || src_bytes % 512 != 0 {
        return Err(CatalogErr::InvalidSize);
    }
    let Some(max_bytes) = dst_sectors.checked_mul(512) else {
        return Err(CatalogErr::OutOfBounds);
    };
    if src_bytes > max_bytes {
        return Err(CatalogErr::InvalidSize);
    }
    let Some(end_lba) = dst_lba.checked_add(dst_sectors) else {
        return Err(CatalogErr::OutOfBounds);
    };
    if end_lba > CATALOG_POOL_START_LBA || end_lba > disk_sectors {
        return Err(CatalogErr::OutOfBounds);
    }
    Ok(())
}

/// Ordered `HVOSCAT1` candidate names for read-only template slot auto-discovery when no
/// explicit `img-bind` override is active:
/// - `slot == 0` (`gui0`): `["xfce", "gui"]` when `prefer_xfce`, else `["gui", "xfce"]`.
/// - `slot == 1` (`deb0`): `["trixie", "debian"]`.
pub fn template_slot_candidates(slot: u32, prefer_xfce: bool) -> &'static [&'static str] {
    match (slot, prefer_xfce) {
        (0, true) => &["xfce", "gui"],
        (0, false) => &["gui", "xfce"],
        (1, _) => &["trixie", "debian"],
        _ => &[],
    }
}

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

// ============================================================================
// HVOSCAT1 Crash-Safe A/B AHCI Image Catalog (4096 B = 8 sectors per copy)
// ============================================================================

/// 8-byte magic for the AHCI image catalog block (`HVOSCAT1`).
pub const HVOS_CAT_MAGIC: [u8; 8] = *b"HVOSCAT1";
/// Catalog format version 1.
pub const HVOS_CAT_VERSION: u32 = 1;
/// Size of one catalog block in bytes (8 x 512-byte sectors).
pub const CATALOG_BYTES: usize = 4096;
/// Number of 512-byte sectors per catalog copy.
pub const CATALOG_SECTORS: u64 = 8;
/// Header size in bytes at the start of each catalog block.
pub const CATALOG_HEADER_BYTES: usize = 128;
/// Entry record size in bytes (`128 + 31 * 128 = 4096`).
pub const CATALOG_ENTRY_BYTES: usize = 128;
/// Maximum number of catalog entries per 4096-byte block.
pub const CATALOG_MAX_ENTRIES: usize = 31;
/// Maximum image name length in bytes.
pub const CATALOG_NAME_MAX: usize = 32;

/// First LBA of Catalog Copy A (`LBA 1..=8`).
pub const CATALOG_LBA_A: u64 = 1;
/// First LBA of Catalog Copy B (`LBA 9..=16`).
pub const CATALOG_LBA_B: u64 = 9;

/// Allocation alignment in 512-byte sectors: 1 MiB = 2048 sectors.
pub const CATALOG_ALIGN_SECTORS: u64 = 2048;

/// Default 1 MiB-aligned start LBA of the AHCI image pool: `258 * 2048 = 528_384` (258 MiB).
///
/// Reserved AHCI ranges strictly below this boundary:
/// - `LBA 0`: `HVOSAHCI` persistent disk superblock
/// - `LBA 1..=8`: `HVOSCAT1` Catalog Copy A
/// - `LBA 9..=16`: `HVOSCAT1` Catalog Copy B
/// - `LBA 24..26`: `host-ahci-probe` non-destructive scratch test sectors
/// - `LBA 2048..526_336`: `host-blk-sync-test`, `PKGCACHE` (`40_000..42_148`), `TEST123` /
///   `TPL_SLOTS` (`43_000..75_771`), and two 128 MiB `NVME_SLOT_STRIDE_SECTORS` (`262_144`)
///   persistent slots (`2048 + 2 * 262_144 = 526_336` = 257 MiB).
pub const CATALOG_POOL_START_LBA: u64 = 258 * CATALOG_ALIGN_SECTORS;

/// Catalog entry flag: slot contains an active image.
pub const CAT_FLAG_VALID: u32 = 1 << 0;
/// Catalog entry flag: read-only template/base image (guest writes refused with `-EPERM`).
pub const CAT_FLAG_RO: u32 = 1 << 1;
/// Catalog entry flag: writable persistent image.
pub const CAT_FLAG_PERSIST: u32 = 1 << 2;
/// Bitmask of all defined catalog entry flags.
pub const CAT_FLAGS_KNOWN: u32 = CAT_FLAG_VALID | CAT_FLAG_RO | CAT_FLAG_PERSIST;

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0100_0000_01b3;

/// Streaming 64-bit FNV-1a hasher used for catalog block checksums and image integrity hashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fnv1a64 {
    state: u64,
}

impl Fnv1a64 {
    pub const fn new() -> Self {
        Self {
            state: FNV1A_OFFSET_BASIS,
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        let mut h = self.state;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(FNV1A_PRIME);
        }
        self.state = h;
    }

    pub const fn finish(&self) -> u64 {
        self.state
    }
}

impl Default for Fnv1a64 {
    fn default() -> Self {
        Self::new()
    }
}

/// Compute the 64-bit FNV-1a checksum of a 4096-byte catalog block with the checksum field
/// (bytes `40..48`) treated as zero.
pub fn catalog_block_checksum(block: &[u8; CATALOG_BYTES]) -> u64 {
    let mut h = Fnv1a64::new();
    h.update(&block[0..40]);
    h.update(&[0u8; 8]);
    h.update(&block[48..CATALOG_BYTES]);
    h.finish()
}

/// Validate a catalog/staged image name: 1..=32 ASCII bytes in `[A-Za-z0-9._-]`, not `.` or `..`.
pub fn validate_image_name(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty() || b.len() > CATALOG_NAME_MAX {
        return false;
    }
    if b == b"." || b == b".." {
        return false;
    }
    b.iter()
        .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// Round a sector count up to a 1 MiB (`CATALOG_ALIGN_SECTORS = 2048`) boundary.
pub const fn align_up_1mib_sectors(sectors: u64) -> Option<u64> {
    let rem = sectors % CATALOG_ALIGN_SECTORS;
    if rem == 0 {
        Some(sectors)
    } else {
        sectors.checked_add(CATALOG_ALIGN_SECTORS - rem)
    }
}

/// Compute the 1 MiB-aligned sector allocation needed to store `byte_size` bytes (`byte_size > 0`).
pub const fn bytes_to_aligned_sectors(byte_size: u64) -> Option<u64> {
    if byte_size == 0 {
        return None;
    }
    let Some(raw_sectors) = byte_size.checked_add(511) else {
        return None;
    };
    align_up_1mib_sectors(raw_sectors / 512)
}

/// Which A/B slot a loaded catalog came from (or `None` when neither copy was valid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogSlot {
    None,
    A,
    B,
}

impl CatalogSlot {
    /// Target LBA for the next crash-safe ping-pong catalog commit.
    pub const fn next_commit_lba(self) -> u64 {
        match self {
            Self::None | Self::B => CATALOG_LBA_A,
            Self::A => CATALOG_LBA_B,
        }
    }

    /// Alternate slot enum for the next commit.
    pub const fn next_commit_slot(self) -> Self {
        match self {
            Self::None | Self::B => Self::A,
            Self::A => Self::B,
        }
    }

    /// Numeric code for ABI reporting (`0 = none, 1 = A, 2 = B`).
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::None => 0,
            Self::A => 1,
            Self::B => 2,
        }
    }
}

/// Errors produced by pure `HVOSCAT1` catalog validation and mutation operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogErr {
    BadMagic,
    BadVersion,
    BadChecksum,
    BadEntryCount,
    BadAlignment,
    OutOfBounds,
    InvalidName,
    InvalidFlags,
    DuplicateName,
    NotFound,
    TableFull,
    NoSpace,
    InvalidSize,
}

/// One decoded 128-byte entry inside an `HVOSCAT1` catalog block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    pub name: [u8; CATALOG_NAME_MAX],
    pub start_lba: u64,
    pub sector_count: u64,
    pub byte_size: u64,
    pub flags: u32,
    pub fnv1a64: u64,
}

impl CatalogEntry {
    pub const fn empty() -> Self {
        Self {
            name: [0u8; CATALOG_NAME_MAX],
            start_lba: 0,
            sector_count: 0,
            byte_size: 0,
            flags: 0,
            fnv1a64: 0,
        }
    }

    pub const fn is_valid(&self) -> bool {
        (self.flags & CAT_FLAG_VALID) != 0
    }

    pub const fn is_ro(&self) -> bool {
        (self.flags & CAT_FLAG_RO) != 0
    }

    pub const fn is_persist(&self) -> bool {
        (self.flags & CAT_FLAG_PERSIST) != 0
    }

    pub fn name_str(&self) -> &str {
        let len = self
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(CATALOG_NAME_MAX);
        core::str::from_utf8(&self.name[..len]).unwrap_or("")
    }
}

/// Allocation plan returned by [`Catalog::plan_import`] prior to streaming DMA writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportPlan {
    pub slot_idx: usize,
    pub name: [u8; CATALOG_NAME_MAX],
    pub start_lba: u64,
    pub sector_count: u64,
    pub new_next_free_lba: u64,
    pub reused_existing: bool,
}

/// Outcome of loading both A/B catalog blocks from LBA `1..=8` and `9..=16`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogLoadResult {
    pub catalog: Catalog,
    pub active_slot: CatalogSlot,
    pub a_valid: bool,
    pub b_valid: bool,
    pub fallback_used: bool,
}

/// In-memory representation of a 4096-byte `HVOSCAT1` catalog block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    pub version: u32,
    pub entry_count: u32,
    pub generation: u64,
    pub pool_start_lba: u64,
    pub next_free_lba: u64,
    pub entries: [CatalogEntry; CATALOG_MAX_ENTRIES],
}

impl Catalog {
    /// Construct an empty catalog anchored at `pool_start_lba` (aligned up to 1 MiB).
    pub fn empty(pool_start_lba: u64) -> Self {
        let aligned =
            align_up_1mib_sectors(pool_start_lba.max(CATALOG_ALIGN_SECTORS)).unwrap_or(u64::MAX);
        Self {
            version: HVOS_CAT_VERSION,
            entry_count: 0,
            generation: 0,
            pool_start_lba: aligned,
            next_free_lba: aligned,
            entries: [CatalogEntry::empty(); CATALOG_MAX_ENTRIES],
        }
    }

    /// Encode this catalog into its 4096-byte on-disk representation with fresh FNV-1a64 checksum.
    pub fn encode(&self) -> [u8; CATALOG_BYTES] {
        let mut buf = [0u8; CATALOG_BYTES];
        buf[0..8].copy_from_slice(&HVOS_CAT_MAGIC);
        buf[8..12].copy_from_slice(&self.version.to_le_bytes());
        buf[12..16].copy_from_slice(&self.entry_count.to_le_bytes());
        buf[16..24].copy_from_slice(&self.generation.to_le_bytes());
        buf[24..32].copy_from_slice(&self.pool_start_lba.to_le_bytes());
        buf[32..40].copy_from_slice(&self.next_free_lba.to_le_bytes());
        // Bytes 40..48 are checksum (zeroed while hashing); 48..128 reserved zero.
        for (i, e) in self.entries.iter().enumerate() {
            let off = CATALOG_HEADER_BYTES + i * CATALOG_ENTRY_BYTES;
            buf[off..off + 32].copy_from_slice(&e.name);
            buf[off + 32..off + 40].copy_from_slice(&e.start_lba.to_le_bytes());
            buf[off + 40..off + 48].copy_from_slice(&e.sector_count.to_le_bytes());
            buf[off + 48..off + 56].copy_from_slice(&e.byte_size.to_le_bytes());
            buf[off + 56..off + 60].copy_from_slice(&e.flags.to_le_bytes());
            // Bytes off+60..off+64 pad = 0.
            buf[off + 64..off + 72].copy_from_slice(&e.fnv1a64.to_le_bytes());
        }
        let csum = catalog_block_checksum(&buf);
        buf[40..48].copy_from_slice(&csum.to_le_bytes());
        buf
    }

    /// Decode and strictly validate one 4096-byte `HVOSCAT1` catalog block.
    pub fn decode(block: &[u8; CATALOG_BYTES], disk_sectors: u64) -> Result<Self, CatalogErr> {
        if block[0..8] != HVOS_CAT_MAGIC {
            return Err(CatalogErr::BadMagic);
        }
        let version = u32::from_le_bytes([block[8], block[9], block[10], block[11]]);
        if version != HVOS_CAT_VERSION {
            return Err(CatalogErr::BadVersion);
        }
        let stored_csum = u64::from_le_bytes([
            block[40], block[41], block[42], block[43], block[44], block[45], block[46], block[47],
        ]);
        if catalog_block_checksum(block) != stored_csum {
            return Err(CatalogErr::BadChecksum);
        }

        let entry_count = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
        if entry_count as usize > CATALOG_MAX_ENTRIES {
            return Err(CatalogErr::BadEntryCount);
        }
        let generation = u64::from_le_bytes([
            block[16], block[17], block[18], block[19], block[20], block[21], block[22], block[23],
        ]);
        let pool_start_lba = u64::from_le_bytes([
            block[24], block[25], block[26], block[27], block[28], block[29], block[30], block[31],
        ]);
        let next_free_lba = u64::from_le_bytes([
            block[32], block[33], block[34], block[35], block[36], block[37], block[38], block[39],
        ]);

        if pool_start_lba < CATALOG_ALIGN_SECTORS
            || pool_start_lba % CATALOG_ALIGN_SECTORS != 0
            || next_free_lba < pool_start_lba
            || next_free_lba % CATALOG_ALIGN_SECTORS != 0
        {
            return Err(CatalogErr::BadAlignment);
        }
        if disk_sectors != 0 && next_free_lba > disk_sectors {
            return Err(CatalogErr::OutOfBounds);
        }

        let mut entries = [CatalogEntry::empty(); CATALOG_MAX_ENTRIES];
        let mut valid_seen = 0u32;

        for (i, slot) in entries.iter_mut().enumerate() {
            let off = CATALOG_HEADER_BYTES + i * CATALOG_ENTRY_BYTES;
            let mut name = [0u8; CATALOG_NAME_MAX];
            name.copy_from_slice(&block[off..off + 32]);
            let start_lba = u64::from_le_bytes(block[off + 32..off + 40].try_into().unwrap());
            let sector_count = u64::from_le_bytes(block[off + 40..off + 48].try_into().unwrap());
            let byte_size = u64::from_le_bytes(block[off + 48..off + 56].try_into().unwrap());
            let flags = u32::from_le_bytes(block[off + 56..off + 60].try_into().unwrap());
            let fnv1a64 = u64::from_le_bytes(block[off + 64..off + 72].try_into().unwrap());

            if (flags & !CAT_FLAGS_KNOWN) != 0 {
                return Err(CatalogErr::InvalidFlags);
            }

            let entry = CatalogEntry {
                name,
                start_lba,
                sector_count,
                byte_size,
                flags,
                fnv1a64,
            };

            if entry.is_valid() {
                if entry.is_ro() && entry.is_persist() {
                    return Err(CatalogErr::InvalidFlags);
                }
                // Enforce clean NUL padding and valid ASCII identifier.
                let nul_pos = entry
                    .name
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(CATALOG_NAME_MAX);
                if entry.name[nul_pos..].iter().any(|&b| b != 0) {
                    return Err(CatalogErr::InvalidName);
                }
                let Ok(name_s) = core::str::from_utf8(&entry.name[..nul_pos]) else {
                    return Err(CatalogErr::InvalidName);
                };
                if !validate_image_name(name_s) {
                    return Err(CatalogErr::InvalidName);
                }
                if byte_size == 0 || sector_count == 0 {
                    return Err(CatalogErr::InvalidSize);
                }
                if start_lba < pool_start_lba
                    || start_lba % CATALOG_ALIGN_SECTORS != 0
                    || sector_count % CATALOG_ALIGN_SECTORS != 0
                {
                    return Err(CatalogErr::BadAlignment);
                }
                let Some(needed_raw) = byte_size.checked_add(511).map(|v| v / 512) else {
                    return Err(CatalogErr::OutOfBounds);
                };
                if needed_raw > sector_count {
                    return Err(CatalogErr::OutOfBounds);
                }
                let Some(end_lba) = start_lba.checked_add(sector_count) else {
                    return Err(CatalogErr::OutOfBounds);
                };
                if end_lba > next_free_lba || (disk_sectors != 0 && end_lba > disk_sectors) {
                    return Err(CatalogErr::OutOfBounds);
                }
                valid_seen += 1;
            }
            *slot = entry;
        }

        if valid_seen != entry_count {
            return Err(CatalogErr::BadEntryCount);
        }

        // Reject duplicate names among valid entries.
        for i in 0..CATALOG_MAX_ENTRIES {
            if !entries[i].is_valid() {
                continue;
            }
            let ni = entries[i].name_str();
            for j in (i + 1)..CATALOG_MAX_ENTRIES {
                if entries[j].is_valid() && entries[j].name_str() == ni {
                    return Err(CatalogErr::DuplicateName);
                }
            }
        }

        Ok(Self {
            version,
            entry_count,
            generation,
            pool_start_lba,
            next_free_lba,
            entries,
        })
    }

    /// Ping-pong A/B loader: decode both copies and select the valid copy with the highest
    /// `generation`. If neither copy is valid, returns an empty catalog anchored at
    /// `default_pool_start` without requiring a reformat.
    pub fn load_ab(
        copy_a: &[u8; CATALOG_BYTES],
        copy_b: &[u8; CATALOG_BYTES],
        disk_sectors: u64,
        default_pool_start: u64,
    ) -> CatalogLoadResult {
        let dec_a = Self::decode(copy_a, disk_sectors).ok();
        let dec_b = Self::decode(copy_b, disk_sectors).ok();
        match (dec_a, dec_b) {
            (Some(a), Some(b)) => {
                if b.generation > a.generation {
                    CatalogLoadResult {
                        catalog: b,
                        active_slot: CatalogSlot::B,
                        a_valid: true,
                        b_valid: true,
                        fallback_used: false,
                    }
                } else {
                    CatalogLoadResult {
                        catalog: a,
                        active_slot: CatalogSlot::A,
                        a_valid: true,
                        b_valid: true,
                        fallback_used: false,
                    }
                }
            }
            (Some(a), None) => CatalogLoadResult {
                catalog: a,
                active_slot: CatalogSlot::A,
                a_valid: true,
                b_valid: false,
                fallback_used: copy_b.iter().any(|&x| x != 0),
            },
            (None, Some(b)) => CatalogLoadResult {
                catalog: b,
                active_slot: CatalogSlot::B,
                a_valid: false,
                b_valid: true,
                fallback_used: copy_a.iter().any(|&x| x != 0),
            },
            (None, None) => CatalogLoadResult {
                catalog: Self::empty(default_pool_start),
                active_slot: CatalogSlot::None,
                a_valid: false,
                b_valid: false,
                fallback_used: false,
            },
        }
    }

    /// Find an active (`VALID`) entry by exact ASCII name.
    pub fn find(&self, name: &str) -> Option<(usize, &CatalogEntry)> {
        self.entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.is_valid() && e.name_str() == name)
    }

    /// Remaining allocatable 512-byte sectors in the image pool.
    pub const fn free_sectors(&self, disk_sectors: u64) -> u64 {
        disk_sectors.saturating_sub(self.next_free_lba)
    }

    /// Plan an import or clone allocation before writing payload sectors.
    ///
    /// - Validates `name`, `byte_size > 0`, and `flags`.
    /// - When `replace == true` and `name` already exists: reuses the existing LBA slot in place
    ///   if `needed_sectors <= existing.sector_count`, otherwise allocates a fresh 1 MiB-aligned
    ///   extent from `next_free_lba`.
    /// - When `replace == false` and `name` already exists: returns [`CatalogErr::DuplicateName`].
    pub fn plan_import(
        &self,
        name: &str,
        byte_size: u64,
        flags: u32,
        replace: bool,
        disk_sectors: u64,
    ) -> Result<ImportPlan, CatalogErr> {
        if !validate_image_name(name) {
            return Err(CatalogErr::InvalidName);
        }
        let eff_flags = flags | CAT_FLAG_VALID;
        if (eff_flags & !CAT_FLAGS_KNOWN) != 0
            || ((eff_flags & CAT_FLAG_RO) != 0 && (eff_flags & CAT_FLAG_PERSIST) != 0)
        {
            return Err(CatalogErr::InvalidFlags);
        }
        let needed_sectors = bytes_to_aligned_sectors(byte_size).ok_or(CatalogErr::InvalidSize)?;

        let mut name_buf = [0u8; CATALOG_NAME_MAX];
        name_buf[..name.len()].copy_from_slice(name.as_bytes());

        if let Some((idx, existing)) = self.find(name) {
            if !replace {
                return Err(CatalogErr::DuplicateName);
            }
            if needed_sectors <= existing.sector_count {
                return Ok(ImportPlan {
                    slot_idx: idx,
                    name: name_buf,
                    start_lba: existing.start_lba,
                    sector_count: existing.sector_count,
                    new_next_free_lba: self.next_free_lba,
                    reused_existing: true,
                });
            }
            let start_lba =
                align_up_1mib_sectors(self.next_free_lba).ok_or(CatalogErr::OutOfBounds)?;
            let end_lba = start_lba
                .checked_add(needed_sectors)
                .ok_or(CatalogErr::OutOfBounds)?;
            if end_lba > disk_sectors {
                return Err(CatalogErr::NoSpace);
            }
            return Ok(ImportPlan {
                slot_idx: idx,
                name: name_buf,
                start_lba,
                sector_count: needed_sectors,
                new_next_free_lba: end_lba,
                reused_existing: false,
            });
        }

        let Some(slot_idx) = self.entries.iter().position(|e| !e.is_valid()) else {
            return Err(CatalogErr::TableFull);
        };
        let start_lba = align_up_1mib_sectors(self.next_free_lba).ok_or(CatalogErr::OutOfBounds)?;
        let end_lba = start_lba
            .checked_add(needed_sectors)
            .ok_or(CatalogErr::OutOfBounds)?;
        if end_lba > disk_sectors {
            return Err(CatalogErr::NoSpace);
        }
        Ok(ImportPlan {
            slot_idx,
            name: name_buf,
            start_lba,
            sector_count: needed_sectors,
            new_next_free_lba: end_lba,
            reused_existing: false,
        })
    }

    /// Commit a verified [`ImportPlan`] into the in-memory catalog and advance `generation`.
    pub fn apply_import(&mut self, plan: ImportPlan, byte_size: u64, flags: u32, fnv1a64: u64) {
        let was_valid = self.entries[plan.slot_idx].is_valid();
        self.entries[plan.slot_idx] = CatalogEntry {
            name: plan.name,
            start_lba: plan.start_lba,
            sector_count: plan.sector_count,
            byte_size,
            flags: flags | CAT_FLAG_VALID,
            fnv1a64,
        };
        if !was_valid {
            self.entry_count += 1;
        }
        if plan.new_next_free_lba > self.next_free_lba {
            self.next_free_lba = plan.new_next_free_lba;
        }
        self.generation = self.generation.saturating_add(1);
    }

    /// Mark an active entry invalid (`CAT_FLAG_VALID` cleared) and advance `generation`.
    pub fn remove(&mut self, name: &str) -> Result<CatalogEntry, CatalogErr> {
        let Some((idx, _)) = self.find(name) else {
            return Err(CatalogErr::NotFound);
        };
        let removed = self.entries[idx];
        self.entries[idx].flags &= !CAT_FLAG_VALID;
        self.entry_count = self.entry_count.saturating_sub(1);
        self.generation = self.generation.saturating_add(1);
        Ok(removed)
    }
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

    #[test]
    fn catalog_encode_decode_roundtrip_and_alignment() {
        const DISK_SECTORS: u64 = 1_048_576; // 512 MiB
        let mut cat = Catalog::empty(CATALOG_POOL_START_LBA);
        assert_eq!(cat.pool_start_lba, CATALOG_POOL_START_LBA);
        assert_eq!(cat.pool_start_lba % CATALOG_ALIGN_SECTORS, 0);
        assert!(cat.pool_start_lba > 2048 + 2 * 262_144);

        // 1.5 MiB + 17 bytes -> must round up to 2 MiB (4096 sectors).
        let sz1 = 1_572_864 + 17;
        let plan1 = cat
            .plan_import("alpine-rootfs.img", sz1, CAT_FLAG_RO, false, DISK_SECTORS)
            .expect("plan1");
        assert_eq!(plan1.start_lba, CATALOG_POOL_START_LBA);
        assert_eq!(plan1.sector_count, 4096);
        assert_eq!(plan1.sector_count % CATALOG_ALIGN_SECTORS, 0);
        assert!(!plan1.reused_existing);
        cat.apply_import(plan1, sz1, CAT_FLAG_RO, 0x1122_3344_5566_7788);
        assert_eq!(cat.generation, 1);
        assert_eq!(cat.entry_count, 1);

        // Second entry starts immediately at next 1 MiB boundary.
        let sz2 = 512;
        let plan2 = cat
            .plan_import("freedoom1.wad", sz2, CAT_FLAG_PERSIST, false, DISK_SECTORS)
            .expect("plan2");
        assert_eq!(plan2.start_lba, CATALOG_POOL_START_LBA + 4096);
        assert_eq!(plan2.sector_count, 2048);
        cat.apply_import(plan2, sz2, CAT_FLAG_PERSIST, 0xAABB_CCDD_EEFF_0011);
        assert_eq!(cat.generation, 2);
        assert_eq!(cat.entry_count, 2);

        let raw = cat.encode();
        assert_eq!(raw.len(), CATALOG_BYTES);
        assert_eq!(&raw[0..8], &HVOS_CAT_MAGIC);

        let dec = Catalog::decode(&raw, DISK_SECTORS).expect("decode");
        assert_eq!(dec, cat);
        assert_eq!(dec.find("alpine-rootfs.img").unwrap().1.byte_size, sz1);
        assert_eq!(
            dec.find("freedoom1.wad").unwrap().1.start_lba,
            plan2.start_lba
        );

        // Flip any bit outside header magic -> checksum failure.
        let mut tampered = raw;
        tampered[200] ^= 0x80;
        assert_eq!(
            Catalog::decode(&tampered, DISK_SECTORS),
            Err(CatalogErr::BadChecksum)
        );
    }

    #[test]
    fn catalog_ab_fallback_and_empty_without_reformat() {
        const DISK_SECTORS: u64 = 1_048_576;
        let zero = [0u8; CATALOG_BYTES];

        // Neither copy exists -> empty catalog, active_slot = None, no reformat needed.
        let empty = Catalog::load_ab(&zero, &zero, DISK_SECTORS, CATALOG_POOL_START_LBA);
        assert_eq!(empty.active_slot, CatalogSlot::None);
        assert_eq!(empty.catalog.entry_count, 0);
        assert_eq!(empty.catalog.generation, 0);
        assert!(!empty.fallback_used);
        assert_eq!(empty.active_slot.next_commit_lba(), CATALOG_LBA_A);

        // Commit gen 1 -> slot A, then gen 2 -> slot B.
        let mut cat1 = empty.catalog;
        let p1 = cat1
            .plan_import("img1", 4096, CAT_FLAG_RO, false, DISK_SECTORS)
            .unwrap();
        cat1.apply_import(p1, 4096, CAT_FLAG_RO, 0x1111);
        let blk_a = cat1.encode();

        let mut cat2 = cat1.clone();
        let p2 = cat2
            .plan_import("img2", 8192, CAT_FLAG_PERSIST, false, DISK_SECTORS)
            .unwrap();
        cat2.apply_import(p2, 8192, CAT_FLAG_PERSIST, 0x2222);
        let blk_b = cat2.encode();

        // Both valid -> picks higher generation (B, gen=2), next commit goes to A.
        let both = Catalog::load_ab(&blk_a, &blk_b, DISK_SECTORS, CATALOG_POOL_START_LBA);
        assert_eq!(both.active_slot, CatalogSlot::B);
        assert_eq!(both.catalog.generation, 2);
        assert!(!both.fallback_used);
        assert_eq!(both.active_slot.next_commit_lba(), CATALOG_LBA_A);

        // Corrupt copy B -> falls back cleanly to copy A (gen=1).
        let mut bad_b = blk_b;
        bad_b[512] ^= 0x55;
        let fb_a = Catalog::load_ab(&blk_a, &bad_b, DISK_SECTORS, CATALOG_POOL_START_LBA);
        assert_eq!(fb_a.active_slot, CatalogSlot::A);
        assert_eq!(fb_a.catalog.generation, 1);
        assert!(fb_a.a_valid && !fb_a.b_valid && fb_a.fallback_used);
        assert_eq!(fb_a.active_slot.next_commit_lba(), CATALOG_LBA_B);

        // Corrupt copy A -> falls back cleanly to copy B (gen=2).
        let mut bad_a = blk_a;
        bad_a[0] ^= 0xFF;
        let fb_b = Catalog::load_ab(&bad_a, &blk_b, DISK_SECTORS, CATALOG_POOL_START_LBA);
        assert_eq!(fb_b.active_slot, CatalogSlot::B);
        assert_eq!(fb_b.catalog.generation, 2);
        assert!(!fb_b.a_valid && fb_b.b_valid && fb_b.fallback_used);
        assert_eq!(fb_b.active_slot.next_commit_lba(), CATALOG_LBA_A);
    }

    #[test]
    fn catalog_name_duplicate_replace_remove_and_bounds() {
        const DISK_SECTORS: u64 = CATALOG_POOL_START_LBA + 4 * CATALOG_ALIGN_SECTORS;
        let mut cat = Catalog::empty(CATALOG_POOL_START_LBA);

        // Name validation.
        assert!(!validate_image_name(""));
        assert!(!validate_image_name("."));
        assert!(!validate_image_name(".."));
        assert!(!validate_image_name("bad/slash"));
        assert!(!validate_image_name("bad space"));
        assert!(!validate_image_name("a23456789012345678901234567890123")); // 33 chars
        assert!(validate_image_name("a2345678901234567890123456789012")); // 32 chars
        assert!(validate_image_name("gui-rootfs_v1.ext4"));

        assert_eq!(
            cat.plan_import("bad/name", 4096, CAT_FLAG_RO, false, DISK_SECTORS),
            Err(CatalogErr::InvalidName)
        );
        assert_eq!(
            cat.plan_import("zero", 0, CAT_FLAG_RO, false, DISK_SECTORS),
            Err(CatalogErr::InvalidSize)
        );
        assert_eq!(
            cat.plan_import(
                "bothflags",
                4096,
                CAT_FLAG_RO | CAT_FLAG_PERSIST,
                false,
                DISK_SECTORS
            ),
            Err(CatalogErr::InvalidFlags)
        );

        // Insert 2 MiB image.
        let p1 = cat
            .plan_import("testimg", 2 * 1024 * 1024, CAT_FLAG_RO, false, DISK_SECTORS)
            .unwrap();
        cat.apply_import(p1, 2 * 1024 * 1024, CAT_FLAG_RO, 0xAAAA);

        // Duplicate rejected without --replace.
        assert_eq!(
            cat.plan_import("testimg", 4096, CAT_FLAG_RO, false, DISK_SECTORS),
            Err(CatalogErr::DuplicateName)
        );

        // --replace with smaller/equal size reuses existing LBA slot in place!
        let p_reuse = cat
            .plan_import("testimg", 1024 * 1024, CAT_FLAG_RO, true, DISK_SECTORS)
            .unwrap();
        assert!(p_reuse.reused_existing);
        assert_eq!(p_reuse.start_lba, p1.start_lba);
        assert_eq!(p_reuse.sector_count, p1.sector_count);
        cat.apply_import(p_reuse, 1024 * 1024, CAT_FLAG_RO, 0xBBBB);
        assert_eq!(cat.entry_count, 1);

        // Exceeding disk capacity returns NoSpace.
        assert_eq!(
            cat.plan_import("too_big", 3 * 1024 * 1024, CAT_FLAG_RO, false, DISK_SECTORS),
            Err(CatalogErr::NoSpace)
        );

        // Remove clears VALID flag and decrements entry_count.
        let rm = cat.remove("testimg").expect("remove");
        assert_eq!(rm.fnv1a64, 0xBBBB);
        assert_eq!(cat.entry_count, 0);
        assert!(cat.find("testimg").is_none());
        assert_eq!(cat.remove("testimg"), Err(CatalogErr::NotFound));

        // Corrupt decode checks: duplicate valid entries in raw block must be rejected.
        let mut dup_cat = Catalog::empty(CATALOG_POOL_START_LBA);
        let a = dup_cat
            .plan_import("dup", 512, CAT_FLAG_RO, false, DISK_SECTORS)
            .unwrap();
        dup_cat.apply_import(a, 512, CAT_FLAG_RO, 1);
        let b = dup_cat
            .plan_import("other", 512, CAT_FLAG_RO, false, DISK_SECTORS)
            .unwrap();
        dup_cat.apply_import(b, 512, CAT_FLAG_RO, 2);
        dup_cat.entries[1].name = dup_cat.entries[0].name;
        let dup_raw = dup_cat.encode();
        assert_eq!(
            Catalog::decode(&dup_raw, DISK_SECTORS),
            Err(CatalogErr::DuplicateName)
        );

        // Corrupt decode check: entry with byte_size > sector_count * 512 rejected.
        let mut bad_sz = Catalog::empty(CATALOG_POOL_START_LBA);
        let c = bad_sz
            .plan_import("img", 512, CAT_FLAG_RO, false, DISK_SECTORS)
            .unwrap();
        bad_sz.apply_import(c, 512, CAT_FLAG_RO, 3);
        bad_sz.entries[0].byte_size = bad_sz.entries[0].sector_count * 512 + 1;
        let bad_sz_raw = bad_sz.encode();
        assert_eq!(
            Catalog::decode(&bad_sz_raw, DISK_SECTORS),
            Err(CatalogErr::OutOfBounds)
        );
    }

    #[test]
    fn slice_seed_and_template_slot_resolution() {
        // Diagnostic probe LBA 32 must not collide with LBA 0, catalog A/B (1..=16),
        // RW probe scratch (24..=25), CoW (43000..47096), /home (47096..55288), or pool (528384..).
        assert!(AHCI_DIAG_SLOT_LBA > 25);
        assert!(AHCI_DIAG_SLOT_LBA < 2048);
        assert!(AHCI_DIAG_SLOT_LBA < COW_SLICE_START_LBA);
        assert_eq!(
            COW_SLICE_START_LBA + COW_SLICE_SECTORS,
            HOME_SLICE_START_LBA
        );
        assert!(HOME_SLICE_START_LBA + HOME_SLICE_SECTORS < CATALOG_POOL_START_LBA);

        // ext4 superblock magic verification at offset 1024 + 56.
        let mut sb = [0u8; 4096];
        assert!(!verify_ext4_superblock(&sb));
        assert!(!verify_ext4_superblock(&sb[..1024]));
        sb[1024 + 56] = 0x53;
        sb[1024 + 57] = 0xEF;
        assert!(verify_ext4_superblock(&sb));

        // Slice range validation.
        const BIG_DISK: u64 = 1_048_576;
        assert_eq!(
            validate_slice_seed_range(COW_SLICE_START_LBA, COW_SLICE_SECTORS, 4096 * 512, BIG_DISK),
            Ok(())
        );
        assert_eq!(
            validate_slice_seed_range(
                HOME_SLICE_START_LBA,
                HOME_SLICE_SECTORS,
                8192 * 512,
                BIG_DISK
            ),
            Ok(())
        );
        // Oversized, unaligned, wrong LBA, or disk too small rejected.
        assert_eq!(
            validate_slice_seed_range(
                COW_SLICE_START_LBA,
                COW_SLICE_SECTORS,
                4096 * 512 + 512,
                BIG_DISK
            ),
            Err(CatalogErr::InvalidSize)
        );
        assert_eq!(
            validate_slice_seed_range(COW_SLICE_START_LBA, COW_SLICE_SECTORS, 5000, BIG_DISK),
            Err(CatalogErr::InvalidSize)
        );
        assert_eq!(
            validate_slice_seed_range(40_000, COW_SLICE_SECTORS, 4096 * 512, BIG_DISK),
            Err(CatalogErr::OutOfBounds)
        );
        assert_eq!(
            validate_slice_seed_range(HOME_SLICE_START_LBA, HOME_SLICE_SECTORS, 8192 * 512, 50_000),
            Err(CatalogErr::OutOfBounds)
        );

        // Auto-discovery preference order for gui0 / deb0.
        assert_eq!(template_slot_candidates(0, true), &["xfce", "gui"]);
        assert_eq!(template_slot_candidates(0, false), &["gui", "xfce"]);
        assert_eq!(template_slot_candidates(1, false), &["trixie", "debian"]);
        assert_eq!(template_slot_candidates(1, true), &["trixie", "debian"]);
        assert!(template_slot_candidates(2, false).is_empty());
    }
}
