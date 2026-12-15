//! `sys-vpn` WireGuard-style tunnel crypto & framing (card 43.2).
//!
//! Pure, heap-free (`no_std`, no `alloc`) implementation of the primitives `dom0`'s
//! unprivileged `sys-vpn` tunnel compartment uses to encapsulate AppVM egress frames so no
//! cleartext frame can transit `sys-firewall`/`sys-net` while the tunnel is down:
//!   * ChaCha20 (RFC 8439) stream cipher;
//!   * Poly1305 one-time MAC;
//!   * ChaCha20-Poly1305 AEAD (RFC 8439 `aead_chacha20poly1305_ietf`);
//!   * the WireGuard-style data transport framing (`type = 4`), which prepends a 4-byte
//!     little-endian `type = 4` (data) + 8-byte little-endian 64-bit counter (the nonce low
//!     half) before the AEAD ciphertext, with the 16-byte `authtag` appended.
//!
//! The key/counter are deterministic here (the KVM gate exchanges no handshake — `sys-vpn` is
//! a compartment relay and `dom0` is the policy broker), so the framing is what makes a
//! cleartext AppVM frame impossible to distinguish from a tunneled one: a *leak* is any frame
//! that reaches `sys-firewall`/`sys-net` without passing the `sys-vpn` relay and carrying a
//! valid tunnel header. This module is included by path into `dom0-rt` (which has no heap),
//! so it must stay `#![no_std]` and allocation-free.
#![allow(dead_code)]

/// 256-bit key.
pub type Key = [u8; 32];

// ---------------------------------------------------------------------------
// ChaCha20 (RFC 8439 §2)
// ---------------------------------------------------------------------------

/// The ChaCha20 quarter round.
fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(12);
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(7);
}

/// The 64-byte ChaCha20 keystream block for `key` / `counter` / 96-bit `nonce`.
pub fn chacha20_block(key: &Key, counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut s: [u32; 16] = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        u32::from_le_bytes(key[0..4].try_into().unwrap()),
        u32::from_le_bytes(key[4..8].try_into().unwrap()),
        u32::from_le_bytes(key[8..12].try_into().unwrap()),
        u32::from_le_bytes(key[12..16].try_into().unwrap()),
        u32::from_le_bytes(key[16..20].try_into().unwrap()),
        u32::from_le_bytes(key[20..24].try_into().unwrap()),
        u32::from_le_bytes(key[24..28].try_into().unwrap()),
        u32::from_le_bytes(key[28..32].try_into().unwrap()),
        counter,
        u32::from_le_bytes(nonce[0..4].try_into().unwrap()),
        u32::from_le_bytes(nonce[4..8].try_into().unwrap()),
        u32::from_le_bytes(nonce[8..12].try_into().unwrap()),
    ];
    let orig = s;
    for _ in 0..10 {
        quarter_round(&mut s, 0, 4, 8, 12);
        quarter_round(&mut s, 1, 5, 9, 13);
        quarter_round(&mut s, 2, 6, 10, 14);
        quarter_round(&mut s, 3, 7, 11, 15);
        quarter_round(&mut s, 0, 5, 10, 15);
        quarter_round(&mut s, 1, 6, 11, 12);
        quarter_round(&mut s, 2, 7, 8, 13);
        quarter_round(&mut s, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for (i, word) in s.iter().enumerate() {
        let v = word.wrapping_add(orig[i]).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&v);
    }
    out
}

/// XORs `data` with the ChaCha20 keystream at `counter`/`nonce`, returning the next counter.
pub fn chacha20_xor(key: &Key, counter: u32, nonce: &[u8; 12], data: &mut [u8]) -> u32 {
    let mut ctr = counter;
    let mut i = 0;
    while i < data.len() {
        let block = chacha20_block(key, ctr, nonce);
        ctr = ctr.wrapping_add(1);
        for b in &block {
            if i >= data.len() {
                break;
            }
            data[i] ^= *b;
            i += 1;
        }
    }
    ctr
}

// ---------------------------------------------------------------------------
// Poly1305 (RFC 8439 §2.5)
// ---------------------------------------------------------------------------
//
// Fixed 130-bit accumulator in five 26-bit limbs (the `poly1305-donna` / RustCrypto layout),
// with `r` clamped per RFC 8439. Verified against the §2.5.2 test vector below.

/// Derives the Poly1305 one-time key (`r || s`) from the first 32 bytes of the ChaCha20
/// block at counter 0.
pub fn poly1305_key(key: &Key, nonce: &[u8; 12]) -> [u8; 32] {
    let block = chacha20_block(key, 0, nonce);
    let mut out = [0u8; 32];
    out.copy_from_slice(&block[..32]);
    out
}

/// The 16-byte Poly1305 tag over `data` under `one_time_key`.
///
/// Implemented with a 130-bit accumulator in 5×26-bit limbs and per-block reduction
/// (`h = (h + block) * r  mod p` for each 16-byte block), following RFC 8439 §2.5.2.
pub fn poly1305(one_time_key: &[u8; 32], data: &[u8]) -> [u8; 16] {
    fn limbs(bytes: &[u8; 16]) -> [u32; 5] {
        [
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()) & 0x3ff_ffff,
            (u32::from_le_bytes(bytes[3..7].try_into().unwrap()) >> 2) & 0x3ff_ffff,
            (u32::from_le_bytes(bytes[6..10].try_into().unwrap()) >> 4) & 0x3ff_ffff,
            (u32::from_le_bytes(bytes[9..13].try_into().unwrap()) >> 6) & 0x3ff_ffff,
            (u32::from_le_bytes(bytes[12..16].try_into().unwrap()) >> 8) & 0x3ff_ffff,
        ]
    }

    // `r` (clamped) and `s` from the one-time key.
    let mut r_key = [0u8; 16];
    r_key.copy_from_slice(&one_time_key[0..16]);
    // Clamp r (RFC 8439 §2.5.1): clear bits and set the two clamp bits.
    r_key[3] &= 15;
    r_key[7] &= 15;
    r_key[11] &= 15;
    r_key[15] &= 15;
    r_key[4] &= 252;
    r_key[8] &= 252;
    r_key[12] &= 252;
    let r = limbs(&r_key);
    let s_limbs = limbs((&one_time_key[16..32]).try_into().unwrap());

    let mut h = [0u32; 5];

    // Process one block of `len` bytes: `h = (h + (block | 1<<(8*len))) * r  mod p`.
    let step = |h: &mut [u32; 5], block: &[u8; 16], len: usize| {
        let mut buf = [0u8; 16];
        buf.copy_from_slice(block);
        let mut c = limbs(&buf);
        // Continuation bit at bit 8*len (len <= 16 -> bit <= 128 -> limb 4, bit 24 max).
        let bit = 8 * len;
        c[bit / 26] |= 1 << (bit % 26);
        for i in 0..5 {
            h[i] += c[i];
        }
        // h = h * r  (5x5 -> 10 limbs), fold 2^130 ≡ 5, carry-reduce.
        let mut d = [0u64; 10];
        for i in 0..5 {
            for j in 0..5 {
                d[i + j] += (h[i] as u64) * (r[j] as u64);
            }
        }
        for k in 5..10 {
            d[k - 5] += d[k] * 5;
            d[k] = 0;
        }
        let mut carry = 0u64;
        for k in 0..5 {
            let v = d[k] + carry;
            h[k] = (v & 0x3ff_ffff) as u32;
            carry = v >> 26;
        }
        if carry != 0 {
            let mut c2 = carry * 5;
            for k in 0..5 {
                let v = h[k] as u64 + c2;
                h[k] = (v & 0x3ff_ffff) as u32;
                c2 = v >> 26;
            }
        }
    };

    let mut idx = 0usize;
    let mut rem = data.len();
    while rem >= 16 {
        let mut block = [0u8; 16];
        block.copy_from_slice(&data[idx..idx + 16]);
        step(&mut h, &block, 16);
        idx += 16;
        rem -= 16;
    }
    // Final partial (or empty) block: length `rem` sets the continuation bit position.
    let mut block = [0u8; 16];
    if rem > 0 {
        block[..rem].copy_from_slice(&data[idx..]);
    }
    step(&mut h, &block, rem);

    // h -> 128-bit LE, + s.
    let mut acc = 0u128;
    for i in (0..5).rev() {
        acc = (acc << 26) | (h[i] as u128);
    }
    let s_acc = {
        let mut v = 0u128;
        for i in (0..5).rev() {
            v = (v << 26) | (s_limbs[i] as u128);
        }
        v
    };
    acc = acc.wrapping_add(s_acc);

    let mut tag = [0u8; 16];
    for (i, byte) in tag.iter_mut().enumerate() {
        *byte = ((acc >> (8 * i)) & 0xFF) as u8;
    }
    tag
}

// ---------------------------------------------------------------------------
// ChaCha20-Poly1305 AEAD (RFC 8439 §2.8, IETF 96-bit nonce)
// ---------------------------------------------------------------------------

/// Maximum AEAD MAC message bytes this fixed-buffer implementation supports.
const AEAD_MAX_MSG: usize = 2048;

fn poly1305_input(aad: &[u8], ciphertext: &[u8], otk: &[u8; 32]) -> [u8; 16] {
    // MAC message = aad || pad16(aad) || ciphertext || pad16(ct) || len(aad) || len(ct)
    let aad_pad = (16 - (aad.len() % 16)) % 16;
    let ct_pad = (16 - (ciphertext.len() % 16)) % 16;
    let msg_len = aad.len() + aad_pad + ciphertext.len() + ct_pad + 16;
    let mut msg = [0u8; AEAD_MAX_MSG];
    debug_assert!(msg_len <= msg.len(), "AEAD MAC message too long");
    let mut o = 0;
    msg[o..o + aad.len()].copy_from_slice(aad);
    o += aad.len() + aad_pad;
    msg[o..o + ciphertext.len()].copy_from_slice(ciphertext);
    o += ciphertext.len() + ct_pad;
    msg[o..o + 8].copy_from_slice(&(aad.len() as u64).to_le_bytes());
    o += 8;
    msg[o..o + 8].copy_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    poly1305(otk, &msg[..msg_len])
}

/// ChaCha20-Poly1305 seal. `out` must be `plaintext.len() + 16` bytes; it is written as
/// `ciphertext || tag`. `aad` is authenticated but not encrypted.
pub fn aead_seal(key: &Key, nonce: &[u8; 12], aad: &[u8], plaintext: &[u8], out: &mut [u8]) {
    debug_assert_eq!(out.len(), plaintext.len() + 16, "AEAD out buffer size");
    let otk = poly1305_key(key, nonce);
    out[..plaintext.len()].copy_from_slice(plaintext);
    let _ = chacha20_xor(key, 1, nonce, &mut out[..plaintext.len()]);
    let tag = poly1305_input(aad, &out[..plaintext.len()], &otk);
    out[plaintext.len()..].copy_from_slice(&tag);
}

/// ChaCha20-Poly1305 open. `input` is `ciphertext || tag`; on a valid tag the plaintext is
/// written to `out` and `true` is returned, otherwise `false`.
pub fn aead_open(key: &Key, nonce: &[u8; 12], aad: &[u8], input: &[u8], out: &mut [u8]) -> bool {
    if input.len() < 16 {
        return false;
    }
    let (ct, tag) = input.split_at(input.len() - 16);
    let otk = poly1305_key(key, nonce);
    let expect = poly1305_input(aad, ct, &otk);
    if !ct_eq(&expect, tag) {
        return false;
    }
    debug_assert_eq!(out.len(), ct.len(), "AEAD open out buffer size");
    out.copy_from_slice(ct);
    let _ = chacha20_xor(key, 1, nonce, out);
    true
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// WireGuard-style data transport framing (`sys-vpn` tunnel, card 43.2)
// ---------------------------------------------------------------------------

/// Transport message type byte for a data packet (WireGuard `type = 4`).
pub const WG_TYPE_DATA: u32 = 4;
/// Tunnel header: `type: u32le` + `counter: u64le` (12 bytes).
pub const TUNNEL_HEADER_LEN: usize = 12;
/// AEAD tag length (16 bytes).
pub const TUNNEL_TAG_LEN: usize = 16;
/// Maximum inner Ethernet frame (14-byte header + a generous MTU).
pub const TUNNEL_INNER_MAX: usize = 1544;
/// A framed tunnel packet fits this many bytes (header + inner + tag + margin).
pub const TUNNEL_MAX: usize = TUNNEL_HEADER_LEN + TUNNEL_INNER_MAX + TUNNEL_TAG_LEN + 64;

/// The deterministic `sys-vpn` tunnel key (32 bytes). Test-only: `dom0` provisions it
/// statically so the KVM gate's tunnel framing is byte-reproducible (no handshake needed).
pub const TUNNEL_KEY: Key = *b"hvos-sys-vpn-test-key-0000000000"; // exactly 32 bytes

/// Builds the 12-byte AEAD nonce: `[0u8; 4] || counter_le` (WireGuard convention).
pub fn tunnel_nonce(counter: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[4..12].copy_from_slice(&counter.to_le_bytes());
    n
}

/// Encapsulates one inner Ethernet frame into a framed tunnel packet:
/// `header(12) || ciphertext || tag(16)`. Returns the framed length.
///
/// AAD is omitted (empty) so encap/decap stay symmetric in the closure model; the tunnel
/// header's type+counter are fully visible while the frame stays encrypted + authenticated.
pub fn tunnel_encap(key: &Key, counter: u64, inner: &[u8], out: &mut [u8]) -> usize {
    debug_assert!(inner.len() <= TUNNEL_INNER_MAX, "inner frame too large");
    let hdr = &mut out[..TUNNEL_HEADER_LEN];
    hdr[0..4].copy_from_slice(&WG_TYPE_DATA.to_le_bytes());
    hdr[4..12].copy_from_slice(&counter.to_le_bytes());
    let nonce = tunnel_nonce(counter);
    let total = TUNNEL_HEADER_LEN + inner.len() + TUNNEL_TAG_LEN;
    debug_assert!(out.len() >= total, "tunnel out buffer too small");
    aead_seal(key, &nonce, &[], inner, &mut out[TUNNEL_HEADER_LEN..total]);
    total
}

/// Decapsulates a framed tunnel packet (`header || ciphertext || tag`), writing the recovered
/// inner frame to `inner_out` and returning its length (`None` on auth failure / bad header).
pub fn tunnel_decap(key: &Key, framed: &[u8], inner_out: &mut [u8]) -> Option<usize> {
    if framed.len() < TUNNEL_HEADER_LEN + TUNNEL_TAG_LEN {
        return None;
    }
    if u32::from_le_bytes(framed[0..4].try_into().unwrap()) != WG_TYPE_DATA {
        return None;
    }
    let counter = u64::from_le_bytes(framed[4..12].try_into().unwrap());
    let nonce = tunnel_nonce(counter);
    let ct = &framed[TUNNEL_HEADER_LEN..];
    let inner_len = ct.len() - TUNNEL_TAG_LEN;
    if inner_len > TUNNEL_INNER_MAX || inner_out.len() < inner_len {
        return None;
    }
    if !aead_open(key, &nonce, &[], ct, &mut inner_out[..inner_len]) {
        return None;
    }
    Some(ct.len() - TUNNEL_TAG_LEN)
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 8439 §2.4.2 ChaCha20 test vector (counter = 1).
    const RFC8439_CHACHA_KEY: Key = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d,
        0x1e, 0x1f,
    ];
    const RFC8439_CHACHA_NONCE: [u8; 12] = [
        0x00, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x4a, 0x00, 0x00, 0x00, 0x00,
    ];
    const RFC8439_CHACHA_KS: &[u8; 64] =
        b"\x10\xf1\xe7\xe4\xd1\x3b\x59\x15\x50\x0f\xdd\x1f\xa3\x20\x71\xc4\
          \xc7\xd1\xf4\xc7\x33\xc0\x68\x03\x04\x22\xaa\x9a\xc3\xd4\x6c\x4e\
          \xd2\x82\x64\x46\x07\x9f\xaa\x09\x14\xc2\xd7\x05\xd9\x8b\x02\xa2\
          \xb5\x12\x9c\xd1\xde\x16\x4e\xb9\xcb\xd0\x83\xe8\xa2\x50\x3c\x4e";

    #[test]
    fn chacha20_rfc8439_block() {
        let block = chacha20_block(&RFC8439_CHACHA_KEY, 1, &RFC8439_CHACHA_NONCE);
        assert_eq!(&block, RFC8439_CHACHA_KS);
    }

    // RFC 8439 §2.5.2 Poly1305 test vector (key material, message -> tag).
    #[test]
    fn poly1305_rfc8439_vector() {
        // Key material = r || s, 32 bytes (little-endian fields).
        let otk: [u8; 32] = [
            0x85, 0xd6, 0xbe, 0x78, 0x57, 0x55, 0x6d, 0x33, 0x7f, 0x44, 0x52, 0xfe, 0x42, 0xd5,
            0x06, 0xa8, // r
            0x01, 0x03, 0x80, 0x8a, 0xfb, 0x0d, 0xb2, 0xfd, 0x4a, 0xbf, 0xf6, 0xaf, 0x41, 0x49,
            0xf5, 0x1b, // s
        ];
        let msg = b"Cryptographic Forum Research Group";
        let tag = poly1305(&otk, msg);
        assert_eq!(
            &tag,
            &[
                0xa8, 0x06, 0x1d, 0xc1, 0x30, 0x51, 0x36, 0xc6, 0xc2, 0x2b, 0x8b, 0xaf, 0x0c, 0x01,
                0x27, 0xa9
            ]
        );
    }

    // RFC 8439 §2.8.2 AEAD test vector.
    const AEAD_KEY: Key = [
        0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d, 0x8e,
        0x8f, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b, 0x9c, 0x9d,
        0x9e, 0x9f,
    ];
    const AEAD_NONCE: [u8; 12] = [
        0x07, 0x00, 0x00, 0x00, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47,
    ];
    const AEAD_AAD: &[u8] = &[
        0x50, 0x51, 0x52, 0x53, 0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
    ];
    const AEAD_PLAINTEXT: &[u8] =
        b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";

    #[test]
    fn chacha20_poly1305_ietf_round_trip() {
        let mut sealed = [0u8; 512];
        aead_seal(
            &AEAD_KEY,
            &AEAD_NONCE,
            AEAD_AAD,
            AEAD_PLAINTEXT,
            &mut sealed[..AEAD_PLAINTEXT.len() + 16],
        );
        let mut pt = [0u8; 512];
        let ok = aead_open(
            &AEAD_KEY,
            &AEAD_NONCE,
            AEAD_AAD,
            &sealed[..AEAD_PLAINTEXT.len() + 16],
            &mut pt[..AEAD_PLAINTEXT.len()],
        );
        assert!(ok);
        assert_eq!(&pt[..AEAD_PLAINTEXT.len()], AEAD_PLAINTEXT);
    }

    #[test]
    fn chacha20_poly1305_rejects_tamper() {
        let mut sealed = [0u8; 512];
        aead_seal(
            &AEAD_KEY,
            &AEAD_NONCE,
            AEAD_AAD,
            AEAD_PLAINTEXT,
            &mut sealed[..AEAD_PLAINTEXT.len() + 16],
        );
        sealed[20] ^= 0x01;
        let mut pt = [0u8; 512];
        let ok = aead_open(
            &AEAD_KEY,
            &AEAD_NONCE,
            AEAD_AAD,
            &sealed[..AEAD_PLAINTEXT.len() + 16],
            &mut pt[..AEAD_PLAINTEXT.len()],
        );
        assert!(!ok);
    }

    #[test]
    fn tunnel_encap_decap_round_trip() {
        let mut inner = [0u8; 64];
        inner[..6].copy_from_slice(&[0xff; 6]);
        inner[12..14].copy_from_slice(&[0x08, 0x00]);
        inner[14..16].copy_from_slice(&[0x45, 0x00]);
        for (i, b) in inner.iter_mut().enumerate().skip(16) {
            *b = i as u8;
        }
        let mut framed = [0u8; TUNNEL_MAX];
        let n = tunnel_encap(&TUNNEL_KEY, 0xAABB_CCDD_0011_2233, &inner, &mut framed);
        assert_eq!(n, TUNNEL_HEADER_LEN + inner.len() + TUNNEL_TAG_LEN);
        assert_eq!(
            u32::from_le_bytes(framed[0..4].try_into().unwrap()),
            WG_TYPE_DATA
        );
        assert_eq!(
            u64::from_le_bytes(framed[4..12].try_into().unwrap()),
            0xAABB_CCDD_0011_2233
        );
        assert_ne!(
            &framed[TUNNEL_HEADER_LEN..TUNNEL_HEADER_LEN + inner.len()],
            &inner[..]
        );
        let mut dec = [0u8; TUNNEL_MAX];
        let m = tunnel_decap(&TUNNEL_KEY, &framed[..n], &mut dec).unwrap();
        assert_eq!(m, inner.len());
        assert_eq!(&dec[..m], &inner[..]);
    }

    #[test]
    fn tunnel_rejects_wrong_key_and_bad_type() {
        let inner = [0u8; 60];
        let mut framed = [0u8; TUNNEL_MAX];
        let n = tunnel_encap(&TUNNEL_KEY, 1, &inner, &mut framed);
        let mut dec = [0u8; TUNNEL_MAX];
        let mut bad_key = TUNNEL_KEY;
        bad_key[0] ^= 0xFF;
        assert!(tunnel_decap(&bad_key, &framed[..n], &mut dec).is_none());
        let mut bad = framed;
        bad[0] = 0x09;
        assert!(tunnel_decap(&TUNNEL_KEY, &bad[..n], &mut dec).is_none());
    }
}
