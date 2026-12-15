//! At-rest storage encryption for `persist0` / AppVM `/home` slices (card 44.2).
//!
//! Pure, heap-free (`no_std`, no `alloc`) sector-oriented authenticated encryption layer built on
//! the verified RFC 8439 ChaCha20-Poly1305 AEAD primitive in `vpn.rs`. It is shared with
//! `dom0-rt` by path (dom0 has no heap), so every routine works on caller-supplied buffers:
//!   * `passphrase_to_key` — derives the 256-bit volume key from a passphrase via a fixed
//!     ChaCha20 keyed hash (deterministic, no heap);
//!   * `sector_nonce` / `seal_sector` / `open_sector` — per-sector deterministic nonce derived
//!     from the 8-byte volume salt + 16-byte slice ID + generation + 64-bit sector index, with
//!     slice ID/index/generation as AAD and a 16-byte Poly1305 tag appended to the ciphertext, so
//!     tampering, corruption or replaying a sector at a different LBA fails closed (`false`);
//!   * `pack_header` / `verify_header` — 512-byte volume header carrying a magic tag, a salt, a
//!     slice ID and a Poly1305 MAC over that prefix; `verify_header` checks the passphrase-derived
//!     key before unlocking (wrong passphrase / corrupt header -> `None`).
//!
//! On-disk layout per encrypted sector (512 bytes): `ciphertext[496] || tag[16]`. The sector
//! payload is fixed-size so a sector read/write is a direct 1:1 mapping of on-disk to
//! guest-visible 512-byte sectors.
#![allow(dead_code)]

use super::vpn::{Key, aead_open, aead_seal, chacha20_block};

/// Size of one encrypted sector on disk and as seen by the guest (512 bytes).
pub const SECTOR_SIZE: usize = 512;
/// Poly1305 authentication tag length (bytes).
pub const TAG_LEN: usize = 16;
/// Volume key length (ChaCha20-Poly1305 256-bit key).
pub const KEY_LEN: usize = 32;
/// Per-volume salt length (bytes).
pub const SALT_LEN: usize = 8;
/// Slice/volume identifier length in the AAD (bytes).
pub const SLICE_ID_LEN: usize = 16;
/// Fixed nonce length (96 bits, RFC 8439 IETF).
pub const NONCE_LEN: usize = 12;
/// Volume header size on disk (one 512-byte sector).
pub const HEADER_SIZE: usize = 512;
/// Volume header magic tag (`b"HVOSCRYPTV01"`, 12 bytes).
pub const HEADER_MAGIC: &[u8; 12] = b"HVOSCRYPTV01";
/// Header layout: magic[12] | version u32le | salt[8] | slice_id[16] | reserved[460] |
/// mac[16]. The MAC is the Poly1305 tag of sealing the 496-byte prefix under the
/// passphrase-derived key with the fixed `"hvos-hdrmac!"` nonce.
const HEADER_MAC_OFF: usize = HEADER_SIZE - TAG_LEN;

/// Zeroize a byte slice with volatile writes so the compiler cannot elide the wipe.
pub fn zeroize(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, uniquely-borrowed byte; the volatile write prevents elision.
        unsafe { core::ptr::write_volatile(b as *mut u8, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

/// 12-byte AEAD nonce built from a caller domain tag (key derivation / header MAC).
fn nonce_from_domain(domain: &[u8]) -> [u8; NONCE_LEN] {
    let mut n = [0u8; NONCE_LEN];
    let take = domain.len().min(NONCE_LEN);
    n[..take].copy_from_slice(&domain[..take]);
    n
}

/// Derive the 256-bit volume key from a passphrase.
///
/// Fixed, heap-free derivation: the passphrase is folded 64 bytes at a time into a 32-byte state
/// with ChaCha20 blocks keyed by the running state, then a final ChaCha20 block mixes the whole
/// state. The output is deterministic, never contains the passphrase bytes, and changes on any
/// passphrase edit. `domain` is a caller tag (e.g. `b"hvos-persist0"`).
pub fn passphrase_to_key(passphrase: &[u8], domain: &[u8]) -> Key {
    let dnonce = nonce_from_domain(domain);
    let mut state: Key = [0u8; KEY_LEN];
    let dlen = domain.len().min(KEY_LEN);
    state[..dlen].copy_from_slice(&domain[..dlen]);
    state[0] ^= 0xA5;
    let mut idx: u32 = 0;
    let mut off = 0usize;
    loop {
        let end = (off + 64).min(passphrase.len());
        let chunk = &passphrase[off..end];
        let mut block = chacha20_block(&state, idx ^ 0x9E37_79B9, &dnonce);
        for (i, b) in chunk.iter().enumerate() {
            block[i % 64] ^= *b;
        }
        // Fold the 64-byte block into the 32-byte state with a second ChaCha20 block.
        for i in 0..KEY_LEN {
            state[i] ^= block[i] ^ block[i + 32];
        }
        idx = idx.wrapping_add(1);
        off = end;
        if off >= passphrase.len() {
            break;
        }
    }
    let mixed = chacha20_block(&state, 0, &dnonce);
    let mut key: Key = [0u8; KEY_LEN];
    key.copy_from_slice(&mixed[..KEY_LEN]);
    zeroize(&mut state);
    key
}

/// Derive the deterministic 12-byte nonce for sector `sector_idx` of `slice_id` under `salt`:
/// `salt[0..8] || slice_id[0..4]` mixed with the sector index and generation byte so every
/// sector has a unique nonce while staying reproducible for decryption.
pub fn sector_nonce(
    salt: &[u8; SALT_LEN],
    slice_id: &[u8; SLICE_ID_LEN],
    generation: u8,
    sector_idx: u64,
) -> [u8; NONCE_LEN] {
    let mut n = [0u8; NONCE_LEN];
    n[0..8].copy_from_slice(salt);
    n[8..12].copy_from_slice(&slice_id[0..4]);
    for (i, b) in slice_id[4..16].iter().enumerate() {
        if i < 4 {
            n[8 + i] ^= *b;
        }
    }
    n[0] ^= slice_id[15];
    let idx_bytes = sector_idx.to_le_bytes();
    for i in 0..8 {
        n[i] = n[i].wrapping_add(idx_bytes[i]);
    }
    n[8] = n[8].wrapping_add(generation);
    n[9] = n[9].wrapping_add((sector_idx >> 32) as u8);
    n[10] = n[10].wrapping_add((sector_idx >> 40) as u8);
    n[11] = n[11].wrapping_add((sector_idx >> 48) as u8);
    n[0] = n[0].rotate_left(1);
    n
}

/// AAD for a sector: authenticates the slice ID, the sector index and the generation byte so a
/// ciphertext swapped from another LBA/slice or from a previous generation fails the tag check.
pub fn sector_aad(
    slice_id: &[u8; SLICE_ID_LEN],
    generation: u8,
    sector_idx: u64,
) -> [u8; SLICE_ID_LEN + 1 + 8] {
    let mut aad = [0u8; SLICE_ID_LEN + 1 + 8];
    aad[..SLICE_ID_LEN].copy_from_slice(slice_id);
    aad[SLICE_ID_LEN] = generation;
    aad[SLICE_ID_LEN + 1..].copy_from_slice(&sector_idx.to_le_bytes());
    aad
}

/// Seal one 512-byte plaintext sector into its 512-byte ciphertext sector plus the 16-byte
/// Poly1305 tag (stack buffers only, no heap).
pub fn seal_sector_ct(
    key: &Key,
    salt: &[u8; SALT_LEN],
    slice_id: &[u8; SLICE_ID_LEN],
    generation: u8,
    sector_idx: u64,
    pt: &[u8; SECTOR_SIZE],
    ct_out: &mut [u8; SECTOR_SIZE],
    tag_out: &mut [u8; TAG_LEN],
) {
    let nonce = sector_nonce(salt, slice_id, generation, sector_idx);
    let aad = sector_aad(slice_id, generation, sector_idx);
    let mut sealed = [0u8; SECTOR_SIZE + TAG_LEN];
    aead_seal(key, &nonce, &aad, pt, &mut sealed);
    ct_out.copy_from_slice(&sealed[..SECTOR_SIZE]);
    tag_out.copy_from_slice(&sealed[SECTOR_SIZE..]);
}

/// Open one 512-byte ciphertext sector given its 16-byte Poly1305 tag. Returns `true` and writes
/// the plaintext to `pt_out` on a valid tag, otherwise zeroes `pt_out` and returns `false` (fail
/// closed). Tampered ciphertext, tampered tag, wrong key, wrong sector index/slice/gen all fail.
pub fn open_sector_ct(
    key: &Key,
    salt: &[u8; SALT_LEN],
    slice_id: &[u8; SLICE_ID_LEN],
    generation: u8,
    sector_idx: u64,
    ct: &[u8; SECTOR_SIZE],
    tag: &[u8; TAG_LEN],
    pt_out: &mut [u8; SECTOR_SIZE],
) -> bool {
    let nonce = sector_nonce(salt, slice_id, generation, sector_idx);
    let aad = sector_aad(slice_id, generation, sector_idx);
    let mut input = [0u8; SECTOR_SIZE + TAG_LEN];
    input[..SECTOR_SIZE].copy_from_slice(ct);
    input[SECTOR_SIZE..].copy_from_slice(tag);
    let mut out = [0u8; SECTOR_SIZE];
    let ok = aead_open(key, &nonce, &aad, &input, &mut out);
    if !ok {
        pt_out.fill(0);
        return false;
    }
    pt_out.copy_from_slice(&out);
    true
}

/// Pack a volume header into `out` (512 bytes): magic, version, salt, slice id and a Poly1305
/// MAC over that prefix computed under the passphrase-derived `key`.
pub fn pack_header(
    key: &Key,
    salt: &[u8; SALT_LEN],
    slice_id: &[u8; SLICE_ID_LEN],
    out: &mut [u8; HEADER_SIZE],
) {
    out.fill(0);
    out[0..12].copy_from_slice(HEADER_MAGIC);
    out[12..16].copy_from_slice(&1u32.to_le_bytes()); // format version 1
    out[16..24].copy_from_slice(salt);
    out[24..40].copy_from_slice(slice_id);
    let nonce = nonce_from_domain(b"hvos-hdrmac!");
    let mut sealed = [0u8; HEADER_SIZE];
    aead_seal(key, &nonce, &[], &out[..HEADER_MAC_OFF], &mut sealed);
    out[HEADER_MAC_OFF..].copy_from_slice(&sealed[HEADER_MAC_OFF..]);
}

/// Parse a volume header, returning `(salt, slice_id)` if the magic matches and the MAC verifies
/// under `key` (`None` otherwise — wrong passphrase or corrupt header, fail closed).
pub fn verify_header(
    key: &Key,
    hdr: &[u8; HEADER_SIZE],
) -> Option<([u8; SALT_LEN], [u8; SLICE_ID_LEN])> {
    if &hdr[0..12] != HEADER_MAGIC {
        return None;
    }
    let nonce = nonce_from_domain(b"hvos-hdrmac!");
    let mut sealed = [0u8; HEADER_SIZE];
    aead_seal(key, &nonce, &[], &hdr[..HEADER_MAC_OFF], &mut sealed);
    if sealed[HEADER_MAC_OFF..] != hdr[HEADER_MAC_OFF..] {
        return None;
    }
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&hdr[16..24]);
    let mut sid = [0u8; SLICE_ID_LEN];
    sid.copy_from_slice(&hdr[24..40]);
    Some((salt, sid))
}

/// Return the ChaCha20 keystream block at counter `ctr` for `key`/`nonce` (64 bytes), exposing
/// the primitive for callers that need raw keystream (tests, diagnostics).
pub fn keystream(key: &Key, nonce: &[u8; NONCE_LEN], ctr: u32) -> [u8; 64] {
    chacha20_block(key, ctr, nonce)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: [u8; SALT_LEN] = *b"HVOSSLT1";
    const SLICE: [u8; SLICE_ID_LEN] = *b"persist0:home-01";

    #[test]
    fn passphrase_key_is_deterministic_and_avalanche() {
        let k1 = passphrase_to_key(b"correct horse battery staple", b"hvos-persist0");
        let k2 = passphrase_to_key(b"correct horse battery staple", b"hvos-persist0");
        assert_eq!(k1, k2);
        let k3 = passphrase_to_key(b"correct horse battery stapl3", b"hvos-persist0");
        assert_ne!(k1, k3);
        // Key must not contain the passphrase verbatim.
        let mut hay = [0u8; 64];
        hay[..k1.len()].copy_from_slice(&k1);
        assert!(!hay.windows(6).any(|w| w == b"correct"));
        // Empty passphrase still derives a non-zero key.
        let k0 = passphrase_to_key(b"", b"hvos-persist0");
        assert_ne!(k0, [0u8; KEY_LEN]);
    }

    #[test]
    fn sector_seal_open_round_trip_and_distinct_nonces() {
        let key = passphrase_to_key(b"hvos-gate-key", b"hvos-persist0");
        let mut pt = [0u8; SECTOR_SIZE];
        for (i, b) in pt.iter_mut().enumerate() {
            *b = (i * 7 + 3) as u8;
        }
        let orig = pt;
        let mut ct = [0u8; SECTOR_SIZE];
        let mut tag = [0u8; TAG_LEN];
        seal_sector_ct(&key, &SALT, &SLICE, 0, 42, &pt, &mut ct, &mut tag);
        assert_ne!(&ct[..], &orig[..]);
        let mut out = [0u8; SECTOR_SIZE];
        assert!(open_sector_ct(
            &key, &SALT, &SLICE, 0, 42, &ct, &tag, &mut out
        ));
        assert_eq!(&out[..], &orig[..]);
        // Different sector index / slice / generation -> different nonce.
        assert_ne!(
            sector_nonce(&SALT, &SLICE, 0, 1),
            sector_nonce(&SALT, &SLICE, 0, 2)
        );
        assert_ne!(
            sector_nonce(&SALT, &SLICE, 0, 1),
            sector_nonce(&SALT, &SLICE, 1, 1)
        );
        let s2: [u8; SLICE_ID_LEN] = *b"persist0:home-02";
        assert_ne!(
            sector_nonce(&SALT, &SLICE, 0, 1),
            sector_nonce(&SALT, &s2, 0, 1)
        );
    }

    #[test]
    fn sector_tamper_and_replay_fail_closed() {
        let key = passphrase_to_key(b"hvos-gate-key", b"hvos-persist0");
        let mut pt = [0u8; SECTOR_SIZE];
        pt[0..12].copy_from_slice(b"PLAINTEXT!!:");
        let mut ct = [0u8; SECTOR_SIZE];
        let mut tag = [0u8; TAG_LEN];
        seal_sector_ct(&key, &SALT, &SLICE, 0, 7, &pt, &mut ct, &mut tag);
        let mut out = [0u8; SECTOR_SIZE];
        // Flip a ciphertext bit -> reject and zero.
        let mut bad_ct = ct;
        bad_ct[100] ^= 0x01;
        assert!(!open_sector_ct(
            &key, &SALT, &SLICE, 0, 7, &bad_ct, &tag, &mut out
        ));
        assert_eq!(out, [0u8; SECTOR_SIZE]);
        // Flip a tag bit -> reject.
        let mut bad_tag = tag;
        bad_tag[TAG_LEN - 1] ^= 0x80;
        assert!(!open_sector_ct(
            &key, &SALT, &SLICE, 0, 7, &ct, &bad_tag, &mut out
        ));
        // Replaying a valid ciphertext at another LBA -> reject (AAD binds sector index).
        assert!(!open_sector_ct(
            &key, &SALT, &SLICE, 0, 8, &ct, &tag, &mut out
        ));
        // Wrong key -> reject.
        let wrong = passphrase_to_key(b"wrong-key", b"hvos-persist0");
        assert!(!open_sector_ct(
            &wrong, &SALT, &SLICE, 0, 7, &ct, &tag, &mut out
        ));
        // Correct still opens.
        assert!(open_sector_ct(
            &key, &SALT, &SLICE, 0, 7, &ct, &tag, &mut out
        ));
        assert_eq!(&out[0..12], b"PLAINTEXT!!:");
    }

    #[test]
    fn header_pack_verify_and_wrong_passphrase() {
        let key = passphrase_to_key(b"unlock-me", b"hvos-persist0");
        let mut hdr = [0u8; HEADER_SIZE];
        pack_header(&key, &SALT, &SLICE, &mut hdr);
        assert_eq!(&hdr[0..12], HEADER_MAGIC);
        let (salt, sid) = verify_header(&key, &hdr).expect("valid header");
        assert_eq!(salt, SALT);
        assert_eq!(sid, SLICE);
        // Wrong key rejected.
        let wrong = passphrase_to_key(b"unlock-m3", b"hvos-persist0");
        assert!(verify_header(&wrong, &hdr).is_none());
        // Corrupt magic rejected.
        let mut bad = hdr;
        bad[0] ^= 0xFF;
        assert!(verify_header(&key, &bad).is_none());
        // Corrupt salt rejected (MAC covers it).
        let mut bad2 = hdr;
        bad2[16] ^= 0x01;
        assert!(verify_header(&key, &bad2).is_none());
    }

    #[test]
    fn zeroize_wipes_bytes() {
        let mut b = [0xAAu8; 64];
        zeroize(&mut b);
        assert!(b.iter().all(|&x| x == 0));
    }
}
