//! Hypervisor-side at-rest storage encryption for `persist0` slices (card 44.2).
//!
//! Encrypted slices are transparently encrypted/decrypted by the kernel at the `persist0` block
//! boundary: the guest sees plaintext 512-byte sectors on virtio-blk while the raw `persist0` disk
//! carries `ChaCha20-Poly1305` ciphertext for every sector + a per-slice 16-byte Poly1305 tag
//! sidecar. The volume key is provisioned by `dom0> crypt-unlock <passphrase>` through
//! `Hc::DomSetDisk(CRYPT_*)` (the kernel derives the key itself from the passphrase, so no
//! plaintext passphrase is stored in the header), and zeroized + locked again by `crypt-lock` /
//! `poweroff`.
//!
//! On-disk layout for an encrypted slice (template range `start_lba..start_lba+sectors`):
//!   * sector `start_lba` (the first sector) holds the 512-byte volume header (`HVOSCRYPTV01`,
//!     salt, slice id, Poly1305 MAC) — it is *not* part of the guest-visible filesystem data
//!     (ext4 puts its superblock at byte 1024 = sector 2, so sector 0 is the spare boot block).
//!   * sectors `start_lba+1..start_lba+sectors` hold the ChaCha20-Poly1305 ciphertext of the
//!     corresponding guest sectors `0..sectors-1`.
//!   * the 16-byte tag of guest sector `i` lives in the per-slice tag sidecar at the tail of
//!     `persist0` (reserved `TAG_AREA_SECTORS` sectors at `cap - TAG_AREA_SECTORS`, two slots of
//!     `MAX_TAG_SECTORS / 32` each; CoW in slot 0, `/home` in slot 1).
//!
//! Enforcement (`slice_prepare_read` / `slice_prepare_write`):
//!   * When `locked`, reads/writes of an encrypted slice fail closed (`Err(())` -> virtio-blk
//!     `VIRTIO_BLK_S_IOERR`), so a guest cannot mount `/home`/CoW until `crypt-unlock`. Locked
//!     reads are audited (`CRYPT_AUDIT_LOCKED`).
//!   * When unlocked, each 512-byte guest read sector is authenticated-decrypted with its tag
//!     (mismatch -> `Err(())`, `failed` counter, `CRYPT_AUDIT_TAMPER`) and each write sector is
//!     encrypted and its tag updated.
//!   * Slices not registered as encrypted (read-only template `gui0`, DISP tmpfs, plain slices)
//!     pass through unchanged.

use crate::smp::IrqSpinLock;
use virtio_modern::crypt_blk::{self, KEY_LEN, SALT_LEN, SECTOR_SIZE, SLICE_ID_LEN, TAG_LEN};

/// Slice IDs for the two persistent AppVM slices (slot 0 layout, card 41.1).
pub const SLICE_HOME: [u8; SLICE_ID_LEN] = *b"persist0:home-01";
pub const SLICE_COW: [u8; SLICE_ID_LEN] = *b"persist0:cow-001";

/// Domain suffix used by `passphrase_to_key` for every `persist0` volume.
pub const KEY_DOMAIN: &[u8] = b"hvos-persist0";

/// Salt embedded in the pre-provisioned encrypted slice headers.
pub const SLICE_SALT: [u8; SALT_LEN] = *b"HVOSSLT1";

/// Largest slice's sectors (8192) -> `8192 / 32 = 256` sidecar sectors; two slices = 512.
/// Two extra sectors at the tail hold the 512-byte volume headers (CoW slot 0, /home slot 1).
const MAX_TAG_SECTORS: u64 = 8192;
const TAG_AREA_SECTORS: u64 = (MAX_TAG_SECTORS / 32) * 2;
const HEADER_AREA_SECTORS: u64 = 2;

/// Where a slice's tag sidecar starts, given the disk capacity (`cap` sectors) and slice slot.
fn tag_area_base(cap: u64, slot: u64) -> u64 {
    cap.saturating_sub(TAG_AREA_SECTORS + HEADER_AREA_SECTORS) + slot * (MAX_TAG_SECTORS / 32)
}

/// Where a slice's 512-byte volume header lives (right after the tag sidecars at the tail).
fn header_lba_for(cap: u64, slot: u64) -> u64 {
    cap.saturating_sub(HEADER_AREA_SECTORS) + slot.min(1)
}

/// One template binding whose persistent slices are encrypted at rest.
#[derive(Clone, Copy)]
struct CryptRange {
    start_lba: u64,
    sectors: u64,
    slice_id: [u8; SLICE_ID_LEN],
    salt: [u8; SALT_LEN],
    generation: u8,
    tag_lba: u64,
    cap: u64,
}

impl CryptRange {
    const fn empty() -> Self {
        Self {
            start_lba: 0,
            sectors: 0,
            slice_id: [0u8; SLICE_ID_LEN],
            salt: [0u8; SALT_LEN],
            generation: 0,
            tag_lba: 0,
            cap: 0,
        }
    }
    fn contains(&self, lba: u64) -> bool {
        self.sectors != 0 && lba >= self.start_lba && lba < self.start_lba + self.sectors
    }
    /// On-disk LBA holding ciphertext of guest sector `g` (1:1 mapping, `start_lba + g`).
    fn disk_lba(&self, guest_sector: u64) -> u64 {
        self.start_lba + guest_sector
    }
    /// Guest sector index for an on-disk LBA inside this range.
    fn guest_sector(&self, lba: u64) -> u64 {
        lba - self.start_lba
    }
    /// Tag sidecar LBA and byte offset for guest sector `g`.
    fn tag_location(&self, guest_sector: u64) -> (u64, usize) {
        let idx = guest_sector as usize;
        let per_sector = SECTOR_SIZE / TAG_LEN; // 32 tags per 512-byte sector
        (
            self.tag_lba + (idx / per_sector) as u64,
            (idx % per_sector) * TAG_LEN,
        )
    }
}

/// Maximum simultaneous encrypted slices (two per persistent AppVM binding, card 41.1).
const MAX_CRYPT_RANGES: usize = 8;

struct CryptState {
    locked: bool,
    key: [u8; KEY_LEN],
    ranges: [CryptRange; MAX_CRYPT_RANGES],
    verified: u64,
    failed: u64,
}

impl CryptState {
    const fn new() -> Self {
        Self {
            locked: true,
            key: [0u8; KEY_LEN],
            ranges: [CryptRange::empty(); MAX_CRYPT_RANGES],
            verified: 0,
            failed: 0,
        }
    }
}

static STATE: IrqSpinLock<CryptState> = IrqSpinLock::new(CryptState::new());

/// `Hc::DomSetDisk` crypt sub-ops.
pub const CRYPT_POLICY: u64 = 20;
pub const CRYPT_UNLOCK: u64 = 21;
pub const CRYPT_LOCK: u64 = 22;
pub const CRYPT_STATUS: u64 = 23;
pub const CRYPT_ENABLE_SLICE: u64 = 24;
pub const CRYPT_TAMPER_SECTOR: u64 = 25;
pub const CRYPT_FORMAT_SLICE: u64 = 26;
pub const CRYPT_VERIFY_SECTOR: u64 = 27;

/// True when an encrypted slice (persistent AppVM `/home` or CoW) is currently locked.
pub fn is_locked() -> bool {
    STATE.lock().locked
}

/// Install a passphrase-derived key (unlock). Returns `Err(Errno::Perm)` when empty.
pub fn unlock(passphrase: &[u8]) -> Result<(), hv_abi::Errno> {
    if passphrase.is_empty() {
        return Err(hv_abi::Errno::Perm);
    }
    let mut k = crypt_blk::passphrase_to_key(passphrase, KEY_DOMAIN);
    let mut st = STATE.lock();
    crypt_blk::zeroize(&mut st.key);
    st.key.copy_from_slice(&k);
    crypt_blk::zeroize(&mut k);
    st.locked = false;
    Ok(())
}

/// Lock again: zeroize the in-memory key material and re-engage locked state.
pub fn lock() {
    let mut st = STATE.lock();
    crypt_blk::zeroize(&mut st.key);
    st.key = [0u8; KEY_LEN];
    st.locked = true;
}

/// Register an encrypted slice range (`start_lba..start_lba+sectors`) with its slice id.
pub fn enable_slice(
    start_lba: u64,
    sectors: u64,
    slice_id: [u8; SLICE_ID_LEN],
    cap: u64,
    tag_lba: u64,
) {
    let mut st = STATE.lock();
    for r in st.ranges.iter_mut() {
        if r.start_lba == start_lba && r.sectors == sectors {
            r.slice_id = slice_id;
            r.salt = SLICE_SALT;
            r.tag_lba = tag_lba;
            r.cap = cap;
            r.generation = 0;
            return;
        }
    }
    for r in st.ranges.iter_mut() {
        if r.sectors == 0 {
            *r = CryptRange {
                start_lba,
                sectors,
                slice_id,
                salt: SLICE_SALT,
                generation: 0,
                tag_lba,
                cap,
            };
            return;
        }
    }
}

/// Clear all encrypted-slice registrations (poweroff / reset).
pub fn disable_all() {
    let mut st = STATE.lock();
    st.ranges = [CryptRange::empty(); MAX_CRYPT_RANGES];
}

/// Snapshot of the stats for `crypt-status`: `(locked, verified, failed, active_slices)`.
pub fn stats() -> (bool, u64, u64, u32) {
    let st = STATE.lock();
    let active = st.ranges.iter().filter(|r| r.sectors != 0).count() as u32;
    (st.locked, st.verified, st.failed, active)
}

fn range_for(st: &CryptState, lba: u64) -> Option<CryptRange> {
    st.ranges.iter().find(|r| r.contains(lba)).copied()
}

/// Read one 512-byte tag-carrying sector from the sidecar.
fn read_tag(tag_lba: u64, off: usize) -> Result<[u8; TAG_LEN], ()> {
    let mut sec = [0u8; SECTOR_SIZE];
    crate::host_blk::read(tag_lba, &mut sec).map_err(|_| ())?;
    let mut tag = [0u8; TAG_LEN];
    tag.copy_from_slice(&sec[off..off + TAG_LEN]);
    Ok(tag)
}

/// Write one tag into the sidecar sector at `(tag_lba, off)`.
fn write_tag(tag_lba: u64, off: usize, tag: &[u8; TAG_LEN]) -> Result<(), ()> {
    let mut sec = [0u8; SECTOR_SIZE];
    crate::host_blk::read(tag_lba, &mut sec).map_err(|_| ())?;
    sec[off..off + TAG_LEN].copy_from_slice(tag);
    crate::host_blk::write(tag_lba, &sec).map_err(|_| ())
}

/// Prepare a host-read buffer covering `start_lba..start_lba + buf.len()/512` for a guest read:
/// decrypt every sector belonging to an encrypted range. `Err(())` when locked or when a tag
/// check fails (fail closed).
pub fn slice_prepare_read(start_lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    if buf.len() % SECTOR_SIZE != 0 || buf.is_empty() {
        return Ok(());
    }
    let mut st = STATE.lock();
    if st.ranges.iter().all(|r| r.sectors == 0) {
        return Ok(());
    }
    let key = st.key;
    let locked = st.locked;
    let n = buf.len() / SECTOR_SIZE;
    let mut verified = 0u64;
    let mut failed = 0u64;
    let mut result = Ok(());
    for s in 0..n {
        let lba = start_lba + s as u64;
        let off = s * SECTOR_SIZE;
        let Some(r) = range_for(&st, lba) else {
            continue;
        };
        if locked {
            crate::hypercall::audit_event(1, hv_abi::CRYPT_AUDIT_LOCKED, r.start_lba);
            result = Err(());
            break;
        }
        let g = r.guest_sector(lba);
        let (tag_lba, tag_off) = r.tag_location(g);
        let mut ct = [0u8; SECTOR_SIZE];
        ct.copy_from_slice(&buf[off..off + SECTOR_SIZE]);
        let Ok(tag) = read_tag(tag_lba, tag_off) else {
            result = Err(());
            break;
        };
        let mut pt = [0u8; SECTOR_SIZE];
        let ok = crypt_blk::open_sector_ct(
            &key,
            &r.salt,
            &r.slice_id,
            r.generation,
            g,
            &ct,
            &tag,
            &mut pt,
        );
        if !ok {
            failed += 1;
            crate::hypercall::audit_event(1, hv_abi::CRYPT_AUDIT_TAMPER, lba);
            buf[off..off + SECTOR_SIZE].fill(0);
            result = Err(());
            break;
        }
        buf[off..off + SECTOR_SIZE].copy_from_slice(&pt);
        verified += 1;
    }
    if verified > 0 {
        st.verified = st.verified.wrapping_add(verified);
    }
    if failed > 0 {
        st.failed = st.failed.wrapping_add(failed);
    }
    result
}

/// Prepare a guest-write buffer covering `start_lba..` before it is written to the host disk:
/// encrypt every sector belonging to an encrypted range and update its sidecar tag. `Err(())`
/// when locked (fail closed).
pub fn slice_prepare_write(start_lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    if buf.len() % SECTOR_SIZE != 0 || buf.is_empty() {
        return Ok(());
    }
    let mut st = STATE.lock();
    if st.ranges.iter().all(|r| r.sectors == 0) {
        return Ok(());
    }
    let key = st.key;
    let locked = st.locked;
    let n = buf.len() / SECTOR_SIZE;
    let mut verified = 0u64;
    let mut result = Ok(());
    for s in 0..n {
        let lba = start_lba + s as u64;
        let off = s * SECTOR_SIZE;
        let Some(r) = range_for(&st, lba) else {
            continue;
        };
        if locked {
            crate::hypercall::audit_event(1, hv_abi::CRYPT_AUDIT_LOCKED, r.start_lba);
            result = Err(());
            break;
        }
        let g = r.guest_sector(lba);
        let (tag_lba, tag_off) = r.tag_location(g);
        let mut pt = [0u8; SECTOR_SIZE];
        pt.copy_from_slice(&buf[off..off + SECTOR_SIZE]);
        let mut ct = [0u8; SECTOR_SIZE];
        let mut tag = [0u8; TAG_LEN];
        crypt_blk::seal_sector_ct(
            &key,
            &r.salt,
            &r.slice_id,
            r.generation,
            g,
            &pt,
            &mut ct,
            &mut tag,
        );
        if write_tag(tag_lba, tag_off, &tag).is_err() {
            result = Err(());
            break;
        }
        buf[off..off + SECTOR_SIZE].copy_from_slice(&ct);
        verified += 1;
    }
    if verified > 0 {
        st.verified = st.verified.wrapping_add(verified);
    }
    result
}

/// Disk capacity in sectors (from `host_blk`).
fn disk_cap() -> u64 {
    crate::host_blk::sectors().unwrap_or(0)
}

/// Encrypt a plain slice in place: sector 0 becomes the volume header, sectors `1..sectors`
/// hold the sealed guest sectors `0..sectors-1` (the plain data sector `i` at `start_lba+i`
/// moves to ciphertext at `start_lba+1+i`), and the per-sector tags are written to the sidecar.
/// Requires an unlocked volume. `slice_id_sel`: `0` = `/home`, `1` = CoW.
pub fn format_slice(start_lba: u64, sectors: u64, slice_id_sel: u64) -> Result<(), hv_abi::Errno> {
    let slice_id = if slice_id_sel == 1 {
        SLICE_COW
    } else {
        SLICE_HOME
    };
    let cap = disk_cap();
    let tag_lba = tag_area_base(cap, slice_id_sel);
    let hdr_lba = header_lba_for(cap, slice_id_sel);
    let st = STATE.lock();
    if st.locked {
        return Err(hv_abi::Errno::Perm);
    }
    let key = st.key;
    drop(st);
    if sectors < 2 || cap < TAG_AREA_SECTORS + HEADER_AREA_SECTORS {
        return Err(hv_abi::Errno::Inval);
    }
    let per_sector = SECTOR_SIZE / TAG_LEN;
    let mut i = 0u64;
    while i < sectors {
        let mut pt = [0u8; SECTOR_SIZE];
        crate::host_blk::read(start_lba + i, &mut pt)?;
        let mut ct = [0u8; SECTOR_SIZE];
        let mut tag = [0u8; TAG_LEN];
        crypt_blk::seal_sector_ct(&key, &SLICE_SALT, &slice_id, 0, i, &pt, &mut ct, &mut tag);
        crate::host_blk::write(start_lba + i, &ct)?;
        let tlba = tag_lba + (i as usize / per_sector) as u64;
        let toff = (i as usize % per_sector) * TAG_LEN;
        write_tag(tlba, toff, &tag).map_err(|_| hv_abi::Errno::NoSys)?;
        i += 1;
    }
    let mut hdr = [0u8; SECTOR_SIZE];
    crypt_blk::pack_header(&key, &SLICE_SALT, &slice_id, &mut hdr);
    hdr[40] = 0; // generation byte
    crate::host_blk::write(hdr_lba, &hdr)?;
    crate::host_blk::flush()?;
    // Register the range so subsequent guest I/O is transparently decrypted.
    enable_slice(start_lba, sectors, slice_id, cap, tag_lba);
    Ok(())
}

/// Verify the Poly1305 tag of guest sector `guest_idx` of the slice at `start_lba`. Returns
/// `Ok(())` when valid, `Err(Errno::Perm)` when tampered/corrupt (increments `failed`, audits
/// `CRYPT_AUDIT_TAMPER`), `Err(Errno::NoEnt)` when not inside an encrypted range, `Err(Perm)`
/// when locked.
pub fn verify_guest_sector(start_lba: u64, guest_idx: u64) -> Result<(), hv_abi::Errno> {
    let st = STATE.lock();
    if st.locked {
        return Err(hv_abi::Errno::Perm);
    }
    let Some(r) = range_for(&st, start_lba) else {
        return Err(hv_abi::Errno::NoEnt);
    };
    let key = st.key;
    drop(st);
    let (tag_lba, tag_off) = r.tag_location(guest_idx);
    let mut ct = [0u8; SECTOR_SIZE];
    crate::host_blk::read(r.disk_lba(guest_idx), &mut ct)?;
    let tag = read_tag(tag_lba, tag_off).map_err(|_| hv_abi::Errno::NoSys)?;
    let mut pt = [0u8; SECTOR_SIZE];
    let ok = crypt_blk::open_sector_ct(
        &key,
        &r.salt,
        &r.slice_id,
        r.generation,
        guest_idx,
        &ct,
        &tag,
        &mut pt,
    );
    if !ok {
        let mut st = STATE.lock();
        st.failed = st.failed.wrapping_add(1);
        drop(st);
        crate::hypercall::audit_event(1, hv_abi::CRYPT_AUDIT_TAMPER, r.disk_lba(guest_idx));
        return Err(hv_abi::Errno::Perm);
    }
    Ok(())
}

/// Read the slice header at `start_lba` from the host disk and verify it under the active key.
/// `slice_id_sel`: `0` = `/home`, `1` = CoW. Registers the range on success.
pub fn enable_and_verify_slice(
    start_lba: u64,
    sectors: u64,
    slice_id_sel: u64,
) -> Result<[u8; SLICE_ID_LEN], hv_abi::Errno> {
    let cap = disk_cap();
    let hdr_lba = header_lba_for(cap, slice_id_sel);
    let mut hdr = [0u8; SECTOR_SIZE];
    crate::host_blk::read(hdr_lba, &mut hdr)?;
    let st = STATE.lock();
    if st.locked {
        return Err(hv_abi::Errno::Perm);
    }
    let key = st.key;
    let (salt, slice_id) = crypt_blk::verify_header(&key, &hdr).ok_or(hv_abi::Errno::Perm)?;
    drop(st);
    let tag_lba = tag_area_base(cap, slice_id_sel);
    let generation = hdr[40];
    let mut st = STATE.lock();
    for r in st.ranges.iter_mut() {
        if r.start_lba == start_lba && r.sectors == sectors {
            r.salt = salt;
            r.slice_id = slice_id;
            r.tag_lba = tag_lba;
            r.cap = cap;
            r.generation = generation;
            return Ok(slice_id);
        }
    }
    for r in st.ranges.iter_mut() {
        if r.sectors == 0 {
            *r = CryptRange {
                start_lba,
                sectors,
                slice_id,
                salt,
                generation,
                tag_lba,
                cap,
            };
            return Ok(slice_id);
        }
    }
    Err(hv_abi::Errno::Busy)
}
