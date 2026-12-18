//! Real WireGuard peer protocol core & `.conf` parser (Batch 49).
//!
//! Pure, `#![no_std]`, zero-`alloc`, zero-external-dependency implementation of the
//! WireGuard protocol (`Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s`, Donenfeld NDSS 2017)
//! shared across `virtio-modern` unit tests, `dom0-rt`, and `xtask`'s host peer responder:
//!   * BLAKE2s (RFC 7693): unkeyed 256-bit hash, keyed 128-bit MAC (`mac1`), HMAC-BLAKE2s,
//!     and WireGuard HKDF (`kdf1`/`kdf2`/`kdf3`);
//!   * Curve25519 / X25519 (RFC 7748): constant-time Montgomery ladder in 5×51-bit limbs
//!     with RFC 7748 §5 clamping and all-zero shared-secret rejection;
//!   * RFC 4648 Base64 strict 32-byte key decoder/encoder;
//!   * Standard WireGuard `.conf` INI parser (`[Interface]` `PrivateKey`/`Address`/optional
//!     `DNS`/`ListenPort`/`MTU`, `[Peer]` `PublicKey`/optional `PresharedKey`/`Endpoint`/
//!     `AllowedIPs`/optional `PersistentKeepalive`) with redacted `Debug` and key zeroization;
//!   * Full `Noise_IKpsk2` handshake initiation (Type 1, 148 B), response (Type 2, 92 B),
//!     TAI64N monotonic timestamp verification, `mac1` verification, and session key derivation;
//!   * Type 4 transport data ChaCha20-Poly1305 AEAD encrypt/decrypt (16-byte WireGuard header,
//!     raw L3 IPv4 packets), 2048-bit sliding replay window (RFC 6479), `AllowedIPs` CIDR
//!     cryptokey routing on both egress and ingress, fail-closed gating before handshake
//!     completion or after session expiry, and keepalive/rekey timer state machine.
#![allow(dead_code)]

use core::fmt;

use super::vpn::{
    Key, VpnPeerEndpoint, WG_DEFAULT_PORT, WG_ETH_HLEN, WG_IP_HLEN, WG_UDP_HLEN, aead_open,
    aead_seal, ct_eq, tunnel_nonce,
};

// ---------------------------------------------------------------------------
// WireGuard Protocol Constants (Donenfeld NDSS 2017 §5-§6)
// ---------------------------------------------------------------------------

/// WireGuard message type 1: Handshake Initiation (148 bytes).
pub const WG_MSG_HANDSHAKE_INIT: u8 = 1;
/// WireGuard message type 2: Handshake Response (92 bytes).
pub const WG_MSG_HANDSHAKE_RESP: u8 = 2;
/// WireGuard message type 3: Cookie Reply (64 bytes).
pub const WG_MSG_COOKIE_REPLY: u8 = 3;
/// WireGuard message type 4: Transport Data (`16 + len + 16` bytes).
pub const WG_MSG_TRANSPORT_DATA: u8 = 4;

/// Fixed byte length of a WireGuard Type 1 Handshake Initiation message.
pub const WG_HANDSHAKE_INIT_LEN: usize = 148;
/// Fixed byte length of a WireGuard Type 2 Handshake Response message.
pub const WG_HANDSHAKE_RESP_LEN: usize = 92;
/// WireGuard Type 4 transport header length (`type[4] + receiver_index[4] + counter[8]`).
pub const WG_TRANSPORT_HDR_LEN: usize = 16;
/// Poly1305 AEAD tag length.
pub const WG_TAG_LEN: usize = 16;
/// Minimum valid Type 4 transport packet length (empty keepalive = 16B header + 16B tag).
pub const WG_KEEPALIVE_LEN: usize = WG_TRANSPORT_HDR_LEN + WG_TAG_LEN;
/// Maximum inner IPv4 packet length carried inside a 1514-byte outer Ethernet frame
/// (`1514 - 42 (outer eth+ip+udp) - 32 (wg hdr+tag) = 1440`).
pub const WG_MAX_INNER_IPV4: usize = 1440;
/// Maximum WireGuard Type 4 packet length (`16 + 1440 + 16 = 1472`).
pub const WG_MAX_TRANSPORT_PKT: usize = WG_TRANSPORT_HDR_LEN + WG_MAX_INNER_IPV4 + WG_TAG_LEN;

/// Noise construction string (§5.4).
pub const NOISE_CONSTRUCTION: &[u8] = b"Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";
/// WireGuard protocol identifier (§5.4).
pub const WG_IDENTIFIER: &[u8] = b"WireGuard v1 zx2c4 Jason@zx2c4.com";
/// Label for MAC1 key derivation (§5.4.4).
pub const WG_LABEL_MAC1: &[u8] = b"mac1----";

/// WireGuard §6.1 / §6.2 session lifetime & rekey thresholds.
pub const REKEY_AFTER_MESSAGES: u64 = 1u64 << 60;
pub const REJECT_AFTER_MESSAGES: u64 = u64::MAX - (1u64 << 13);
pub const REKEY_AFTER_TIME_SECS: u64 = 120;
pub const REJECT_AFTER_TIME_SECS: u64 = 180;
pub const REKEY_TIMEOUT_SECS: u64 = 5;
pub const KEEPALIVE_TIMEOUT_SECS: u64 = 10;

/// Maximum number of `AllowedIPs` CIDRs per `[Peer]` section.
pub const WG_MAX_ALLOWED_IPS: usize = 16;
/// Maximum number of `DNS` IPv4 servers per `[Interface]` section.
pub const WG_MAX_DNS: usize = 4;

/// Zeroize a byte slice using volatile writes so the compiler cannot elide clearing secrets.
pub fn zeroize(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned mutable reference to a `u8` inside `buf`.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

fn is_all_zero(buf: &[u8]) -> bool {
    let mut acc = 0u8;
    for &b in buf {
        acc |= b;
    }
    acc == 0
}

// ---------------------------------------------------------------------------
// BLAKE2s (RFC 7693), HMAC-BLAKE2s & WireGuard HKDF
// ---------------------------------------------------------------------------

const BLAKE2S_IV: [u32; 8] = [
    0x6A09_E667,
    0xBB67_AE85,
    0x3C6E_F372,
    0xA54F_F53A,
    0x510E_527F,
    0x9B05_688C,
    0x1F83_D9AB,
    0x5BE0_CD19,
];

const BLAKE2S_SIGMA: [[usize; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

/// Streaming RFC 7693 BLAKE2s hasher (supports 1..=32 byte digest and 0..=32 byte key).
#[derive(Clone)]
pub struct Blake2s {
    h: [u32; 8],
    t: u64,
    buf: [u8; 64],
    buf_len: usize,
    out_len: usize,
}

impl Blake2s {
    pub fn new(out_len: usize, key: &[u8]) -> Self {
        debug_assert!((1..=32).contains(&out_len));
        debug_assert!(key.len() <= 32);
        let mut h = BLAKE2S_IV;
        h[0] ^= 0x0101_0000 ^ ((key.len() as u32) << 8) ^ (out_len as u32);
        let mut st = Self {
            h,
            t: 0,
            buf: [0u8; 64],
            buf_len: 0,
            out_len,
        };
        if !key.is_empty() {
            st.buf[..key.len()].copy_from_slice(key);
            st.buf_len = 64;
        }
        st
    }

    #[inline(always)]
    fn g(v: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize, x: u32, y: u32) {
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(12);
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
        v[d] = (v[d] ^ v[a]).rotate_right(8);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(7);
    }

    fn compress(&mut self, block: &[u8; 64], last: bool) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        let mut v = [0u32; 16];
        v[..8].copy_from_slice(&self.h);
        v[8..16].copy_from_slice(&BLAKE2S_IV);
        v[12] ^= self.t as u32;
        v[13] ^= (self.t >> 32) as u32;
        if last {
            v[14] = !v[14];
        }
        for s in &BLAKE2S_SIGMA {
            Self::g(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
            Self::g(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
            Self::g(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
            Self::g(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
            Self::g(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
            Self::g(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
            Self::g(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
            Self::g(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
        }
        for i in 0..8 {
            self.h[i] ^= v[i] ^ v[i + 8];
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        let mut off = 0;
        while off < data.len() {
            if self.buf_len == 64 {
                self.t = self.t.wrapping_add(64);
                let block = self.buf;
                self.compress(&block, false);
                self.buf_len = 0;
            }
            let take = (64 - self.buf_len).min(data.len() - off);
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[off..off + take]);
            self.buf_len += take;
            off += take;
        }
    }

    pub fn finalize(mut self, out: &mut [u8]) {
        debug_assert!(out.len() >= self.out_len);
        self.t = self.t.wrapping_add(self.buf_len as u64);
        for b in &mut self.buf[self.buf_len..] {
            *b = 0;
        }
        let block = self.buf;
        self.compress(&block, true);
        let mut full = [0u8; 32];
        for i in 0..8 {
            full[i * 4..i * 4 + 4].copy_from_slice(&self.h[i].to_le_bytes());
        }
        out[..self.out_len].copy_from_slice(&full[..self.out_len]);
    }
}

/// Unkeyed BLAKE2s-256 over `data`.
pub fn blake2s_256(data: &[u8]) -> [u8; 32] {
    let mut h = Blake2s::new(32, &[]);
    h.update(data);
    let mut out = [0u8; 32];
    h.finalize(&mut out);
    out
}

/// Unkeyed BLAKE2s-256 over the concatenation `a || b`.
pub fn blake2s_256_pair(a: &[u8], b: &[u8]) -> [u8; 32] {
    let mut h = Blake2s::new(32, &[]);
    h.update(a);
    h.update(b);
    let mut out = [0u8; 32];
    h.finalize(&mut out);
    out
}

/// Keyed BLAKE2s-128 MAC (`key.len() <= 32`), used for WireGuard `mac1`/`mac2`.
pub fn blake2s_128_keyed(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut h = Blake2s::new(16, key);
    h.update(data);
    let mut out = [0u8; 16];
    h.finalize(&mut out);
    out
}

/// RFC 2104 HMAC-BLAKE2s-256 (`B = 64`).
pub fn hmac_blake2s(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let kh = blake2s_256(key);
        k_block[..32].copy_from_slice(&kh);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Blake2s::new(32, &[]);
    inner.update(&ipad);
    inner.update(data);
    let mut inner_hash = [0u8; 32];
    inner.finalize(&mut inner_hash);

    let mut outer = Blake2s::new(32, &[]);
    outer.update(&opad);
    outer.update(&inner_hash);
    let mut out = [0u8; 32];
    outer.finalize(&mut out);
    zeroize(&mut k_block);
    zeroize(&mut inner_hash);
    out
}

fn hmac_blake2s_pair(key: &[u8], a: &[u8], b: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let kh = blake2s_256(key);
        k_block[..32].copy_from_slice(&kh);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Blake2s::new(32, &[]);
    inner.update(&ipad);
    inner.update(a);
    inner.update(b);
    let mut inner_hash = [0u8; 32];
    inner.finalize(&mut inner_hash);

    let mut outer = Blake2s::new(32, &[]);
    outer.update(&opad);
    outer.update(&inner_hash);
    let mut out = [0u8; 32];
    outer.finalize(&mut out);
    zeroize(&mut k_block);
    zeroize(&mut inner_hash);
    out
}

/// WireGuard HKDF-1 (§5.4): `tau1 = HMAC(HMAC(key, input), [0x01])`.
pub fn kdf1(key: &[u8; 32], input: &[u8]) -> [u8; 32] {
    let mut tau0 = hmac_blake2s(key, input);
    let tau1 = hmac_blake2s(&tau0, &[0x01]);
    zeroize(&mut tau0);
    tau1
}

/// WireGuard HKDF-2 (§5.4): returns `(tau1, tau2)`.
pub fn kdf2(key: &[u8; 32], input: &[u8]) -> ([u8; 32], [u8; 32]) {
    let mut tau0 = hmac_blake2s(key, input);
    let tau1 = hmac_blake2s(&tau0, &[0x01]);
    let tau2 = hmac_blake2s_pair(&tau0, &tau1, &[0x02]);
    zeroize(&mut tau0);
    (tau1, tau2)
}

/// WireGuard HKDF-3 (§5.4): returns `(tau1, tau2, tau3)`.
pub fn kdf3(key: &[u8; 32], input: &[u8]) -> ([u8; 32], [u8; 32], [u8; 32]) {
    let mut tau0 = hmac_blake2s(key, input);
    let tau1 = hmac_blake2s(&tau0, &[0x01]);
    let tau2 = hmac_blake2s_pair(&tau0, &tau1, &[0x02]);
    let tau3 = hmac_blake2s_pair(&tau0, &tau2, &[0x03]);
    zeroize(&mut tau0);
    (tau1, tau2, tau3)
}

// ---------------------------------------------------------------------------
// Curve25519 / X25519 (RFC 7748, 5×51-bit constant-time Montgomery ladder)
// ---------------------------------------------------------------------------

const MASK51: u64 = (1u64 << 51) - 1;

#[derive(Clone, Copy)]
struct Fe([u64; 5]);

impl Fe {
    const ZERO: Self = Self([0, 0, 0, 0, 0]);
    const ONE: Self = Self([1, 0, 0, 0, 0]);

    fn from_bytes(b: &[u8; 32]) -> Self {
        let load64 = |off: usize| -> u64 {
            u64::from_le_bytes([
                b[off],
                b[off + 1],
                b[off + 2],
                b[off + 3],
                b[off + 4],
                b[off + 5],
                b[off + 6],
                b[off + 7],
            ])
        };
        let t0 = load64(0);
        let t1 = load64(6) >> 3;
        let t2 = load64(12) >> 6;
        let t3 = load64(19) >> 1;
        // RFC 7748 §5: mask bit 255 of the u-coordinate.
        let t4 = (load64(24) >> 12) & MASK51;
        Self([
            t0 & MASK51,
            t1 & MASK51,
            t2 & MASK51,
            t3 & MASK51,
            t4 & MASK51,
        ])
    }

    #[inline]
    fn reduce(mut l: [u64; 5]) -> Self {
        let mut c = l[0] >> 51;
        l[0] &= MASK51;
        l[1] += c;
        c = l[1] >> 51;
        l[1] &= MASK51;
        l[2] += c;
        c = l[2] >> 51;
        l[2] &= MASK51;
        l[3] += c;
        c = l[3] >> 51;
        l[3] &= MASK51;
        l[4] += c;
        c = l[4] >> 51;
        l[4] &= MASK51;
        l[0] += c * 19;
        c = l[0] >> 51;
        l[0] &= MASK51;
        l[1] += c;
        Self(l)
    }

    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::reduce([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
            self.0[3] + rhs.0[3],
            self.0[4] + rhs.0[4],
        ])
    }

    #[inline]
    fn sub(self, rhs: Self) -> Self {
        // Add 2*p = 2*(2^255 - 19) before subtracting so limbs stay non-negative.
        Self::reduce([
            (self.0[0] + 0x000f_ffff_ffff_ffda) - rhs.0[0],
            (self.0[1] + 0x000f_ffff_ffff_fffe) - rhs.0[1],
            (self.0[2] + 0x000f_ffff_ffff_fffe) - rhs.0[2],
            (self.0[3] + 0x000f_ffff_ffff_fffe) - rhs.0[3],
            (self.0[4] + 0x000f_ffff_ffff_fffe) - rhs.0[4],
        ])
    }

    fn mul(self, rhs: Self) -> Self {
        let a = self.0;
        let b = rhs.0;
        let b1_19 = (b[1] as u128) * 19;
        let b2_19 = (b[2] as u128) * 19;
        let b3_19 = (b[3] as u128) * 19;
        let b4_19 = (b[4] as u128) * 19;

        let mut t0 = (a[0] as u128) * (b[0] as u128)
            + (a[1] as u128) * b4_19
            + (a[2] as u128) * b3_19
            + (a[3] as u128) * b2_19
            + (a[4] as u128) * b1_19;
        let mut t1 = (a[0] as u128) * (b[1] as u128)
            + (a[1] as u128) * (b[0] as u128)
            + (a[2] as u128) * b4_19
            + (a[3] as u128) * b3_19
            + (a[4] as u128) * b2_19;
        let mut t2 = (a[0] as u128) * (b[2] as u128)
            + (a[1] as u128) * (b[1] as u128)
            + (a[2] as u128) * (b[0] as u128)
            + (a[3] as u128) * b4_19
            + (a[4] as u128) * b3_19;
        let mut t3 = (a[0] as u128) * (b[3] as u128)
            + (a[1] as u128) * (b[2] as u128)
            + (a[2] as u128) * (b[1] as u128)
            + (a[3] as u128) * (b[0] as u128)
            + (a[4] as u128) * b4_19;
        let mut t4 = (a[0] as u128) * (b[4] as u128)
            + (a[1] as u128) * (b[3] as u128)
            + (a[2] as u128) * (b[2] as u128)
            + (a[3] as u128) * (b[1] as u128)
            + (a[4] as u128) * (b[0] as u128);

        let mask = MASK51 as u128;
        let mut c = t0 >> 51;
        let mut r0 = (t0 & mask) as u64;
        t1 += c;
        c = t1 >> 51;
        let mut r1 = (t1 & mask) as u64;
        t2 += c;
        c = t2 >> 51;
        let r2 = (t2 & mask) as u64;
        t3 += c;
        c = t3 >> 51;
        let r3 = (t3 & mask) as u64;
        t4 += c;
        c = t4 >> 51;
        let r4 = (t4 & mask) as u64;

        t0 = (r0 as u128) + c * 19;
        c = t0 >> 51;
        r0 = (t0 & mask) as u64;
        r1 += c as u64;
        Self([r0, r1, r2, r3, r4])
    }

    #[inline]
    fn sq(self) -> Self {
        self.mul(self)
    }

    fn pow2k(mut self, k: usize) -> Self {
        for _ in 0..k {
            self = self.sq();
        }
        self
    }

    #[inline]
    fn mul_a24(self) -> Self {
        const A24: u128 = 121_665;
        let mask = MASK51 as u128;
        let mut t0 = (self.0[0] as u128) * A24;
        let mut t1 = (self.0[1] as u128) * A24;
        let mut t2 = (self.0[2] as u128) * A24;
        let mut t3 = (self.0[3] as u128) * A24;
        let mut t4 = (self.0[4] as u128) * A24;

        let mut c = t0 >> 51;
        let mut r0 = (t0 & mask) as u64;
        t1 += c;
        c = t1 >> 51;
        let mut r1 = (t1 & mask) as u64;
        t2 += c;
        c = t2 >> 51;
        let r2 = (t2 & mask) as u64;
        t3 += c;
        c = t3 >> 51;
        let r3 = (t3 & mask) as u64;
        t4 += c;
        c = t4 >> 51;
        let r4 = (t4 & mask) as u64;

        t0 = (r0 as u128) + c * 19;
        c = t0 >> 51;
        r0 = (t0 & mask) as u64;
        r1 += c as u64;
        Self([r0, r1, r2, r3, r4])
    }

    /// Modular multiplicative inverse `self^(p - 2) mod (2^255 - 19)`.
    fn invert(self) -> Self {
        let z2 = self.sq();
        let z9 = z2.pow2k(2).mul(self);
        let z11 = z9.mul(z2);
        let z2_5_0 = z11.sq().mul(z9);
        let z2_10_0 = z2_5_0.pow2k(5).mul(z2_5_0);
        let z2_20_0 = z2_10_0.pow2k(10).mul(z2_10_0);
        let z2_40_0 = z2_20_0.pow2k(20).mul(z2_20_0);
        let z2_50_0 = z2_40_0.pow2k(10).mul(z2_10_0);
        let z2_100_0 = z2_50_0.pow2k(50).mul(z2_50_0);
        let z2_200_0 = z2_100_0.pow2k(100).mul(z2_100_0);
        let z2_250_0 = z2_200_0.pow2k(50).mul(z2_50_0);
        z2_250_0.pow2k(5).mul(z11)
    }

    fn cswap(swap: u64, a: &mut Self, b: &mut Self) {
        let mask = 0u64.wrapping_sub(swap & 1);
        for i in 0..5 {
            let x = mask & (a.0[i] ^ b.0[i]);
            a.0[i] ^= x;
            b.0[i] ^= x;
        }
    }

    fn to_bytes(self) -> [u8; 32] {
        let mut h = Self::reduce(self.0).0;
        // Full carry propagation.
        let mut c = h[0] >> 51;
        h[0] &= MASK51;
        for i in 1..5 {
            h[i] += c;
            c = h[i] >> 51;
            h[i] &= MASK51;
        }
        h[0] += c * 19;
        c = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c;

        // Constant-time canonical reduction mod p = 2^255 - 19:
        // q = 1 iff h >= 2^255 - 19.
        let mut q = (h[0] + 19) >> 51;
        q = (h[1] + q) >> 51;
        q = (h[2] + q) >> 51;
        q = (h[3] + q) >> 51;
        q = (h[4] + q) >> 51;

        h[0] += 19 * q;
        let mut carry = h[0] >> 51;
        h[0] &= MASK51;
        for i in 1..5 {
            h[i] += carry;
            carry = h[i] >> 51;
            h[i] &= MASK51;
        }

        // Pack five 51-bit limbs into 32 little-endian bytes.
        let mut out = [0u8; 32];
        let w0 = h[0] | (h[1] << 51);
        let w1 = (h[1] >> 13) | (h[2] << 38);
        let w2 = (h[2] >> 26) | (h[3] << 25);
        let w3 = (h[3] >> 39) | (h[4] << 12);
        out[0..8].copy_from_slice(&w0.to_le_bytes());
        out[8..16].copy_from_slice(&w1.to_le_bytes());
        out[16..24].copy_from_slice(&w2.to_le_bytes());
        out[24..32].copy_from_slice(&w3.to_le_bytes());
        out
    }
}

/// RFC 7748 X25519 scalar multiplication (`scalar * u_coord`).
pub fn x25519(scalar: &[u8; 32], u_coord: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;

    let x_1 = Fe::from_bytes(u_coord);
    let mut x_2 = Fe::ONE;
    let mut z_2 = Fe::ZERO;
    let mut x_3 = x_1;
    let mut z_3 = Fe::ONE;
    let mut swap = 0u64;

    let mut t = 254isize;
    while t >= 0 {
        let kt = u64::from((k[(t as usize) >> 3] >> ((t as usize) & 7)) & 1);
        swap ^= kt;
        Fe::cswap(swap, &mut x_2, &mut x_3);
        Fe::cswap(swap, &mut z_2, &mut z_3);
        swap = kt;

        let a = x_2.add(z_2);
        let aa = a.sq();
        let b = x_2.sub(z_2);
        let bb = b.sq();
        let e = aa.sub(bb);
        let c = x_3.add(z_3);
        let d = x_3.sub(z_3);
        let da = d.mul(a);
        let cb = c.mul(b);
        x_3 = da.add(cb).sq();
        z_3 = x_1.mul(da.sub(cb).sq());
        x_2 = aa.mul(bb);
        z_2 = e.mul(aa.add(e.mul_a24()));
        t -= 1;
    }
    Fe::cswap(swap, &mut x_2, &mut x_3);
    Fe::cswap(swap, &mut z_2, &mut z_3);
    zeroize(&mut k);

    x_2.mul(z_2.invert()).to_bytes()
}

/// Computes the X25519 public key for `private_key` (basepoint `u = 9`).
pub fn x25519_public_key(private_key: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519(private_key, &base)
}

/// X25519 Diffie-Hellman returning `None` if the shared secret is all-zero (RFC 7748 §6.1).
pub fn x25519_dh(private_key: &[u8; 32], peer_public: &[u8; 32]) -> Option<[u8; 32]> {
    let shared = x25519(private_key, peer_public);
    if is_all_zero(&shared) {
        None
    } else {
        Some(shared)
    }
}

// ---------------------------------------------------------------------------
// Base64 (RFC 4648) strict 32-byte WireGuard key codec
// ---------------------------------------------------------------------------

const B64_ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Encodes a 32-byte key into standard 44-character RFC 4648 base64 (`[u8; 44]`).
pub fn encode_base64_32(key: &[u8; 32]) -> [u8; 44] {
    let mut out = [b'='; 44];
    let mut si = 0usize;
    let mut di = 0usize;
    while si < 30 {
        let v = (u32::from(key[si]) << 16) | (u32::from(key[si + 1]) << 8) | u32::from(key[si + 2]);
        out[di] = B64_ALPHA[((v >> 18) & 0x3f) as usize];
        out[di + 1] = B64_ALPHA[((v >> 12) & 0x3f) as usize];
        out[di + 2] = B64_ALPHA[((v >> 6) & 0x3f) as usize];
        out[di + 3] = B64_ALPHA[(v & 0x3f) as usize];
        si += 3;
        di += 4;
    }
    // Final 2 bytes -> 3 base64 chars + '='.
    let v = (u32::from(key[30]) << 16) | (u32::from(key[31]) << 8);
    out[40] = B64_ALPHA[((v >> 18) & 0x3f) as usize];
    out[41] = B64_ALPHA[((v >> 12) & 0x3f) as usize];
    out[42] = B64_ALPHA[((v >> 6) & 0x3f) as usize];
    out[43] = b'=';
    out
}

/// Strictly decodes a 44-character RFC 4648 base64 string into a 32-byte WireGuard key.
pub fn decode_base64_32(s: &str) -> Result<[u8; 32], WgConfigError> {
    let bytes = s.as_bytes();
    if bytes.len() != 44 || bytes[43] != b'=' {
        return Err(WgConfigError::InvalidBase64);
    }
    let mut out = [0u8; 32];
    let mut si = 0usize;
    let mut di = 0usize;
    while si < 40 {
        let a = b64_val(bytes[si]).ok_or(WgConfigError::InvalidBase64)?;
        let b = b64_val(bytes[si + 1]).ok_or(WgConfigError::InvalidBase64)?;
        let c = b64_val(bytes[si + 2]).ok_or(WgConfigError::InvalidBase64)?;
        let d = b64_val(bytes[si + 3]).ok_or(WgConfigError::InvalidBase64)?;
        let v = (u32::from(a) << 18) | (u32::from(b) << 12) | (u32::from(c) << 6) | u32::from(d);
        out[di] = ((v >> 16) & 0xff) as u8;
        out[di + 1] = ((v >> 8) & 0xff) as u8;
        out[di + 2] = (v & 0xff) as u8;
        si += 4;
        di += 3;
    }
    // Final 3 chars + '=' (must have zero trailing pad bits).
    let a = b64_val(bytes[40]).ok_or(WgConfigError::InvalidBase64)?;
    let b = b64_val(bytes[41]).ok_or(WgConfigError::InvalidBase64)?;
    let c = b64_val(bytes[42]).ok_or(WgConfigError::InvalidBase64)?;
    if (c & 0x03) != 0 {
        return Err(WgConfigError::InvalidBase64);
    }
    let v = (u32::from(a) << 18) | (u32::from(b) << 12) | (u32::from(c) << 6);
    out[30] = ((v >> 16) & 0xff) as u8;
    out[31] = ((v >> 8) & 0xff) as u8;
    Ok(out)
}

// ---------------------------------------------------------------------------
// IPv4 CIDR & Standard WireGuard `.conf` Parser
// ---------------------------------------------------------------------------

/// IPv4 CIDR prefix (`addr/prefix`, `prefix <= 32`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CidrV4 {
    pub addr: [u8; 4],
    pub prefix: u8,
}

impl CidrV4 {
    pub const ZERO: Self = Self {
        addr: [0; 4],
        prefix: 0,
    };

    /// Returns `true` if `ip` lies within this IPv4 CIDR block.
    pub const fn matches(&self, ip: [u8; 4]) -> bool {
        if self.prefix == 0 {
            return true;
        }
        if self.prefix >= 32 {
            return ip[0] == self.addr[0]
                && ip[1] == self.addr[1]
                && ip[2] == self.addr[2]
                && ip[3] == self.addr[3];
        }
        let mask = !0u32 << (32 - self.prefix);
        let a = u32::from_be_bytes(self.addr) & mask;
        let b = u32::from_be_bytes(ip) & mask;
        a == b
    }
}

/// Errors produced when parsing a WireGuard `.conf` profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WgConfigError {
    MalformedLine,
    UnknownSection,
    MissingInterface,
    MissingPeer,
    MissingPrivateKey,
    MissingAddress,
    MissingPeerPublicKey,
    MissingEndpoint,
    MissingAllowedIps,
    InvalidBase64,
    InvalidKey,
    InvalidIpv4,
    InvalidCidr,
    InvalidEndpoint,
    InvalidPort,
    InvalidKeepalive,
    InvalidMtu,
    TooManyAllowedIps,
    TooManyDns,
}

impl WgConfigError {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::MalformedLine => "malformed line",
            Self::UnknownSection => "unknown section",
            Self::MissingInterface => "missing [Interface]",
            Self::MissingPeer => "missing [Peer]",
            Self::MissingPrivateKey => "missing PrivateKey",
            Self::MissingAddress => "missing Address",
            Self::MissingPeerPublicKey => "missing Peer PublicKey",
            Self::MissingEndpoint => "missing Peer Endpoint",
            Self::MissingAllowedIps => "missing AllowedIPs",
            Self::InvalidBase64 => "invalid base64 key",
            Self::InvalidKey => "invalid Curve25519 key",
            Self::InvalidIpv4 => "invalid IPv4 address",
            Self::InvalidCidr => "invalid IPv4 CIDR",
            Self::InvalidEndpoint => "invalid Endpoint",
            Self::InvalidPort => "invalid UDP port",
            Self::InvalidKeepalive => "invalid PersistentKeepalive",
            Self::InvalidMtu => "invalid MTU",
            Self::TooManyAllowedIps => "too many AllowedIPs entries",
            Self::TooManyDns => "too many DNS entries",
        }
    }
}

/// Parsed WireGuard `.conf` profile (zero-`alloc`, secrets redacted in `Debug`).
#[derive(Clone, Copy)]
pub struct WgConfig {
    private_key: [u8; 32],
    pub public_key: [u8; 32],
    pub address: CidrV4,
    pub listen_port: u16,
    pub dns: [[u8; 4]; WG_MAX_DNS],
    pub dns_len: usize,
    pub mtu: Option<u16>,
    pub peer_public_key: [u8; 32],
    preshared_key: [u8; 32],
    pub has_preshared_key: bool,
    pub endpoint_ip: [u8; 4],
    pub endpoint_port: u16,
    pub allowed_ips: [CidrV4; WG_MAX_ALLOWED_IPS],
    pub allowed_ips_len: usize,
    pub persistent_keepalive: u16,
}

impl fmt::Debug for WgConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pub_b64 = encode_base64_32(&self.public_key);
        let peer_b64 = encode_base64_32(&self.peer_public_key);
        let pub_prefix = core::str::from_utf8(&pub_b64[..8]).unwrap_or("?");
        let peer_prefix = core::str::from_utf8(&peer_b64[..8]).unwrap_or("?");
        f.debug_struct("WgConfig")
            .field("private_key", &"<redacted>")
            .field("public_key_prefix", &pub_prefix)
            .field("address", &self.address)
            .field("listen_port", &self.listen_port)
            .field("dns_len", &self.dns_len)
            .field("peer_public_prefix", &peer_prefix)
            .field(
                "preshared_key",
                &if self.has_preshared_key {
                    "<set>"
                } else {
                    "<none>"
                },
            )
            .field("endpoint_ip", &self.endpoint_ip)
            .field("endpoint_port", &self.endpoint_port)
            .field("allowed_ips_len", &self.allowed_ips_len)
            .field("persistent_keepalive", &self.persistent_keepalive)
            .finish()
    }
}

impl WgConfig {
    /// Returns the static private key for cryptographic operations only (never log!).
    pub const fn private_key(&self) -> &[u8; 32] {
        &self.private_key
    }

    /// Returns the optional preshared key (all-zero if unset; never log!).
    pub const fn preshared_key(&self) -> &[u8; 32] {
        &self.preshared_key
    }

    /// Zeroizes secret key material in place.
    pub fn clear_secrets(&mut self) {
        zeroize(&mut self.private_key);
        zeroize(&mut self.preshared_key);
        self.has_preshared_key = false;
    }

    /// Returns `true` iff `ip` matches at least one `AllowedIPs` CIDR entry.
    pub fn allows_ip(&self, ip: [u8; 4]) -> bool {
        let mut i = 0;
        while i < self.allowed_ips_len {
            if self.allowed_ips[i].matches(ip) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Writes a concise, redacted status summary (NEVER contains private or preshared keys).
    pub fn fmt_status(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        let peer_b64 = encode_base64_32(&self.peer_public_key);
        let peer_prefix = core::str::from_utf8(&peer_b64[..8]).unwrap_or("????????");
        write!(
            w,
            "endpoint={}.{}.{}.{}:{} addr={}.{}.{}.{}/{} allowed={} keepalive={}s psk={} peer={}...",
            self.endpoint_ip[0],
            self.endpoint_ip[1],
            self.endpoint_ip[2],
            self.endpoint_ip[3],
            self.endpoint_port,
            self.address.addr[0],
            self.address.addr[1],
            self.address.addr[2],
            self.address.addr[3],
            self.address.prefix,
            self.allowed_ips_len,
            self.persistent_keepalive,
            if self.has_preshared_key { "yes" } else { "no" },
            peer_prefix,
        )
    }
}

fn parse_u16_decimal(s: &str) -> Option<u16> {
    if s.is_empty() {
        return None;
    }
    let mut v: u32 = 0;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v * 10 + u32::from(b - b'0');
        if v > u32::from(u16::MAX) {
            return None;
        }
    }
    Some(v as u16)
}

/// Parses a dotted-quad IPv4 address (`a.b.c.d`).
pub fn parse_ipv4(s: &str) -> Result<[u8; 4], WgConfigError> {
    let mut out = [0u8; 4];
    let mut idx = 0usize;
    for part in s.split('.') {
        if idx >= 4 || part.is_empty() || part.len() > 3 {
            return Err(WgConfigError::InvalidIpv4);
        }
        let mut v: u16 = 0;
        for b in part.bytes() {
            if !b.is_ascii_digit() {
                return Err(WgConfigError::InvalidIpv4);
            }
            v = v * 10 + u16::from(b - b'0');
        }
        if v > 255 {
            return Err(WgConfigError::InvalidIpv4);
        }
        out[idx] = v as u8;
        idx += 1;
    }
    if idx != 4 {
        return Err(WgConfigError::InvalidIpv4);
    }
    Ok(out)
}

/// Parses an IPv4 CIDR (`a.b.c.d/p`, `0 <= p <= 32`).
pub fn parse_cidr_v4(s: &str) -> Result<CidrV4, WgConfigError> {
    let (ip_s, pfx_s) = s.split_once('/').ok_or(WgConfigError::InvalidCidr)?;
    let addr = parse_ipv4(ip_s.trim()).map_err(|_| WgConfigError::InvalidCidr)?;
    let pfx = parse_u16_decimal(pfx_s.trim()).ok_or(WgConfigError::InvalidCidr)?;
    if pfx > 32 {
        return Err(WgConfigError::InvalidCidr);
    }
    Ok(CidrV4 {
        addr,
        prefix: pfx as u8,
    })
}

/// Parses an IPv4 `Endpoint = <ipv4>:<port>` string (`port != 0`).
pub fn parse_endpoint_v4(s: &str) -> Result<([u8; 4], u16), WgConfigError> {
    let (ip_s, port_s) = s.rsplit_once(':').ok_or(WgConfigError::InvalidEndpoint)?;
    let ip = parse_ipv4(ip_s.trim()).map_err(|_| WgConfigError::InvalidEndpoint)?;
    let port = parse_u16_decimal(port_s.trim()).ok_or(WgConfigError::InvalidPort)?;
    if port == 0 {
        return Err(WgConfigError::InvalidPort);
    }
    Ok((ip, port))
}

fn eq_ascii_ci(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Parses a standard WireGuard `.conf` profile (`[Interface]` + `[Peer]`).
///
/// Pure, zero-`std`, zero-`alloc`. Validates Base64 keys, non-zero Curve25519 keys,
/// IPv4 `Address`/`DNS`/`Endpoint`, `AllowedIPs` CIDRs, and optional `PersistentKeepalive`.
pub fn parse_wg_conf(text: &str) -> Result<WgConfig, WgConfigError> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        None,
        Interface,
        Peer,
    }

    let mut sec = Section::None;
    let mut saw_interface = false;
    let mut saw_peer = false;

    let mut private_key: Option<[u8; 32]> = None;
    let mut address: Option<CidrV4> = None;
    let mut listen_port: u16 = WG_DEFAULT_PORT;
    let mut dns = [[0u8; 4]; WG_MAX_DNS];
    let mut dns_len = 0usize;
    let mut mtu: Option<u16> = None;

    let mut peer_public_key: Option<[u8; 32]> = None;
    let mut preshared_key = [0u8; 32];
    let mut has_preshared_key = false;
    let mut endpoint: Option<([u8; 4], u16)> = None;
    let mut allowed_ips = [CidrV4::ZERO; WG_MAX_ALLOWED_IPS];
    let mut allowed_ips_len = 0usize;
    let mut persistent_keepalive: u16 = 0;

    for raw_line in text.lines() {
        // Strip inline `#` or `;` comments and trim whitespace.
        let line = match raw_line.find(['#', ';']) {
            Some(pos) => &raw_line[..pos],
            None => raw_line,
        }
        .trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let hdr = line[1..line.len() - 1].trim();
            if eq_ascii_ci(hdr, "Interface") {
                sec = Section::Interface;
                saw_interface = true;
            } else if eq_ascii_ci(hdr, "Peer") {
                sec = Section::Peer;
                saw_peer = true;
            } else {
                return Err(WgConfigError::UnknownSection);
            }
            continue;
        }
        let (k_raw, v_raw) = line.split_once('=').ok_or(WgConfigError::MalformedLine)?;
        let key = k_raw.trim();
        let val = v_raw.trim();
        if key.is_empty() || val.is_empty() {
            return Err(WgConfigError::MalformedLine);
        }

        match sec {
            Section::None => return Err(WgConfigError::MalformedLine),
            Section::Interface => {
                if eq_ascii_ci(key, "PrivateKey") {
                    let k = decode_base64_32(val)?;
                    if is_all_zero(&k) {
                        return Err(WgConfigError::InvalidKey);
                    }
                    private_key = Some(k);
                } else if eq_ascii_ci(key, "Address") {
                    // Take first IPv4 CIDR (allow comma-separated list; ignore IPv6 entries if IPv4 present).
                    let mut found_v4 = None;
                    for item in val.split(',') {
                        let it = item.trim();
                        if it.is_empty() {
                            return Err(WgConfigError::InvalidCidr);
                        }
                        if it.contains(':') {
                            continue;
                        }
                        let cidr = if it.contains('/') {
                            parse_cidr_v4(it)?
                        } else {
                            CidrV4 {
                                addr: parse_ipv4(it).map_err(|_| WgConfigError::InvalidCidr)?,
                                prefix: 32,
                            }
                        };
                        if found_v4.is_none() {
                            found_v4 = Some(cidr);
                        }
                    }
                    address = Some(found_v4.ok_or(WgConfigError::InvalidCidr)?);
                } else if eq_ascii_ci(key, "DNS") {
                    for item in val.split(',') {
                        let it = item.trim();
                        if it.is_empty() {
                            return Err(WgConfigError::InvalidIpv4);
                        }
                        if it.contains(':') {
                            continue;
                        }
                        if dns_len >= WG_MAX_DNS {
                            return Err(WgConfigError::TooManyDns);
                        }
                        dns[dns_len] = parse_ipv4(it)?;
                        dns_len += 1;
                    }
                } else if eq_ascii_ci(key, "ListenPort") {
                    let p = parse_u16_decimal(val).ok_or(WgConfigError::InvalidPort)?;
                    if p == 0 {
                        return Err(WgConfigError::InvalidPort);
                    }
                    listen_port = p;
                } else if eq_ascii_ci(key, "MTU") {
                    let m = parse_u16_decimal(val).ok_or(WgConfigError::InvalidMtu)?;
                    if m < 576 {
                        return Err(WgConfigError::InvalidMtu);
                    }
                    mtu = Some(m);
                }
            }
            Section::Peer => {
                if eq_ascii_ci(key, "PublicKey") {
                    let k = decode_base64_32(val)?;
                    if is_all_zero(&k) {
                        return Err(WgConfigError::InvalidKey);
                    }
                    peer_public_key = Some(k);
                } else if eq_ascii_ci(key, "PresharedKey") {
                    preshared_key = decode_base64_32(val)?;
                    has_preshared_key = !is_all_zero(&preshared_key);
                } else if eq_ascii_ci(key, "Endpoint") {
                    endpoint = Some(parse_endpoint_v4(val)?);
                } else if eq_ascii_ci(key, "AllowedIPs") {
                    for item in val.split(',') {
                        let it = item.trim();
                        if it.is_empty() {
                            return Err(WgConfigError::InvalidCidr);
                        }
                        if it.contains(':') {
                            continue;
                        }
                        if allowed_ips_len >= WG_MAX_ALLOWED_IPS {
                            return Err(WgConfigError::TooManyAllowedIps);
                        }
                        allowed_ips[allowed_ips_len] = parse_cidr_v4(it)?;
                        allowed_ips_len += 1;
                    }
                } else if eq_ascii_ci(key, "PersistentKeepalive") {
                    if eq_ascii_ci(val, "off") {
                        persistent_keepalive = 0;
                    } else {
                        persistent_keepalive =
                            parse_u16_decimal(val).ok_or(WgConfigError::InvalidKeepalive)?;
                    }
                }
            }
        }
    }

    if !saw_interface {
        return Err(WgConfigError::MissingInterface);
    }
    if !saw_peer {
        return Err(WgConfigError::MissingPeer);
    }
    let priv_k = private_key.ok_or(WgConfigError::MissingPrivateKey)?;
    let addr = address.ok_or(WgConfigError::MissingAddress)?;
    let peer_pub = peer_public_key.ok_or(WgConfigError::MissingPeerPublicKey)?;
    let (ep_ip, ep_port) = endpoint.ok_or(WgConfigError::MissingEndpoint)?;
    if allowed_ips_len == 0 {
        return Err(WgConfigError::MissingAllowedIps);
    }
    let pub_k = x25519_public_key(&priv_k);
    if is_all_zero(&pub_k) {
        return Err(WgConfigError::InvalidKey);
    }

    Ok(WgConfig {
        private_key: priv_k,
        public_key: pub_k,
        address: addr,
        listen_port,
        dns,
        dns_len,
        mtu,
        peer_public_key: peer_pub,
        preshared_key,
        has_preshared_key,
        endpoint_ip: ep_ip,
        endpoint_port: ep_port,
        allowed_ips,
        allowed_ips_len,
        persistent_keepalive,
    })
}

// ---------------------------------------------------------------------------
// 2048-bit Sliding Anti-Replay Window (RFC 6479 / WireGuard §5.4.6)
// ---------------------------------------------------------------------------

const REPLAY_WORDS: usize = 32; // 32 * 64 = 2048 bits
const REPLAY_WINDOW_BITS: u64 = (REPLAY_WORDS * 64) as u64;

/// 2048-packet sliding-window anti-replay bitmap (RFC 6479 / WireGuard §5.4.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WgReplayWindow {
    seen_any: bool,
    highest: u64,
    words: [u64; REPLAY_WORDS],
}

impl Default for WgReplayWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl WgReplayWindow {
    pub const fn new() -> Self {
        Self {
            seen_any: false,
            highest: 0,
            words: [0u64; REPLAY_WORDS],
        }
    }

    pub fn reset(&mut self) {
        self.seen_any = false;
        self.highest = 0;
        self.words = [0u64; REPLAY_WORDS];
    }

    /// Checks whether `counter` is fresh without mutating the window.
    pub fn would_accept(&self, counter: u64) -> bool {
        if counter >= REJECT_AFTER_MESSAGES {
            return false;
        }
        if !self.seen_any {
            return true;
        }
        if counter > self.highest {
            return true;
        }
        let diff = self.highest - counter;
        if diff >= REPLAY_WINDOW_BITS {
            return false;
        }
        let word = (diff / 64) as usize;
        let bit = (diff % 64) as u32;
        (self.words[word] & (1u64 << bit)) == 0
    }

    /// Records an authenticated `counter` in the sliding window (call ONLY after AEAD open!).
    pub fn accept(&mut self, counter: u64) {
        if !self.seen_any {
            self.seen_any = true;
            self.highest = counter;
            self.words = [0u64; REPLAY_WORDS];
            self.words[0] = 1;
            return;
        }
        if counter > self.highest {
            let diff = counter - self.highest;
            if diff >= REPLAY_WINDOW_BITS {
                self.words = [0u64; REPLAY_WORDS];
            } else {
                let word_shift = (diff / 64) as usize;
                let bit_shift = (diff % 64) as u32;
                let mut i = REPLAY_WORDS - 1;
                loop {
                    let mut val = if i >= word_shift {
                        self.words[i - word_shift] << bit_shift
                    } else {
                        0
                    };
                    if bit_shift > 0 && i > word_shift {
                        val |= self.words[i - word_shift - 1] >> (64 - bit_shift);
                    }
                    self.words[i] = val;
                    if i == 0 {
                        break;
                    }
                    i -= 1;
                }
            }
            self.words[0] |= 1;
            self.highest = counter;
        } else {
            let diff = self.highest - counter;
            if diff < REPLAY_WINDOW_BITS {
                let word = (diff / 64) as usize;
                let bit = (diff % 64) as u32;
                self.words[word] |= 1u64 << bit;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Noise_IKpsk2 Handshake + Session State Machine
// ---------------------------------------------------------------------------

/// Protocol / fail-closed error returned by WireGuard handshake and transport operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WgError {
    /// Tunnel is down or unconfigured (fail-closed kill-switch).
    KillSwitch,
    /// Config is loaded, but the Noise_IK handshake has not completed (fail-closed).
    HandshakeIncomplete,
    /// Active session exceeded `REJECT_AFTER_TIME_SECS` or `REJECT_AFTER_MESSAGES`.
    SessionExpired,
    /// Inner IPv4 packet address does not match `Peer.AllowedIPs` (fail-closed).
    AllowedIpsDenied,
    /// Invalid or non-IPv4 inner packet.
    InvalidInnerPacket,
    /// Packet exceeds WireGuard MTU or caller buffer capacity.
    Oversized,
    /// Unexpected message type, wrong length, or unknown receiver index.
    InvalidMessage,
    /// `mac1` authentication failed.
    BadMac1,
    /// AEAD authentication failed or unexpected peer static key.
    AuthFailed,
    /// Replay detected (TAI64N timestamp rollback or sliding replay window reject).
    Replay,
    /// Curve25519 low-order point produced an all-zero DH shared secret.
    WeakKey,
}

/// Lifecycle state of a WireGuard peer session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WgState {
    /// No `.conf` loaded or explicitly brought down (fail-closed).
    Unconfigured,
    /// `.conf` loaded; handshake not yet initiated (fail-closed).
    Configured,
    /// Type 1 Handshake Initiation sent; awaiting Type 2 Response (fail-closed).
    HandshakeInitiated,
    /// Noise_IK handshake complete; session transport keys active.
    Established,
}

/// Timer-driven action returned by [`WgPeerSession::poll_timers`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WgTimerAction {
    None,
    /// Caller should transmit a Type 1 Handshake Initiation (initial, retry, or rekey).
    SendHandshakeInit,
    /// Caller should transmit an empty 32-byte Type 4 keepalive packet.
    SendKeepalive,
    /// Active session exceeded `REJECT_AFTER_TIME_SECS` or `REJECT_AFTER_MESSAGES` and was wiped.
    SessionExpired,
}

fn noise_initial_chaining_key() -> [u8; 32] {
    blake2s_256(NOISE_CONSTRUCTION)
}

fn noise_initial_hash(ck: &[u8; 32]) -> [u8; 32] {
    blake2s_256_pair(ck, WG_IDENTIFIER)
}

fn compute_mac1(peer_pub: &[u8; 32], msg_prefix: &[u8]) -> [u8; 16] {
    let mac1_key = blake2s_256_pair(WG_LABEL_MAC1, peer_pub);
    blake2s_128_keyed(&mac1_key, msg_prefix)
}

/// Encodes `(unix_secs, nanos)` into WireGuard's 12-byte big-endian TAI64N timestamp.
pub fn encode_tai64n(unix_secs: u64, nanos: u32) -> [u8; 12] {
    const TAI64_EPOCH_OFFSET: u64 = 0x4000_0000_0000_000a;
    let mut out = [0u8; 12];
    let secs = TAI64_EPOCH_OFFSET.wrapping_add(unix_secs);
    out[0..8].copy_from_slice(&secs.to_be_bytes());
    out[8..12].copy_from_slice(&(nanos % 1_000_000_000).to_be_bytes());
    out
}

#[derive(Clone, Copy)]
struct PendingHandshake {
    chaining_key: [u8; 32],
    hash: [u8; 32],
    ephemeral_priv: [u8; 32],
    local_index: u32,
    started_at: u64,
}

impl PendingHandshake {
    fn zeroize(&mut self) {
        zeroize(&mut self.chaining_key);
        zeroize(&mut self.hash);
        zeroize(&mut self.ephemeral_priv);
        self.local_index = 0;
        self.started_at = 0;
    }
}

#[derive(Clone, Copy)]
struct TransportSession {
    tx_key: Key,
    rx_key: Key,
    local_index: u32,
    remote_index: u32,
    tx_nonce: u64,
    rx_replay: WgReplayWindow,
    created_at: u64,
    last_tx_at: u64,
    last_rx_at: u64,
    rekey_triggered: bool,
}

impl TransportSession {
    fn zeroize(&mut self) {
        zeroize(&mut self.tx_key);
        zeroize(&mut self.rx_key);
        self.local_index = 0;
        self.remote_index = 0;
        self.tx_nonce = 0;
        self.rx_replay.reset();
        self.created_at = 0;
        self.last_tx_at = 0;
        self.last_rx_at = 0;
        self.rekey_triggered = false;
    }
}

/// Real WireGuard Initiator + Transport state machine (pure, zero-`alloc`, fail-closed).
pub struct WgPeerSession {
    pub state: WgState,
    config: Option<WgConfig>,
    pending: Option<PendingHandshake>,
    session: Option<TransportSession>,
    next_index: u32,
    tai64n_seq: u32,
    pub handshakes_initiated: u64,
    pub handshakes_established: u64,
    pub tx_packets: u64,
    pub rx_packets: u64,
    pub tx_keepalives: u64,
    pub rx_keepalives: u64,
    pub dropped_fail_closed: u64,
    pub dropped_allowed_ips: u64,
    pub dropped_auth: u64,
    pub dropped_replay: u64,
}

impl Default for WgPeerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl WgPeerSession {
    pub const fn new() -> Self {
        Self {
            state: WgState::Unconfigured,
            config: None,
            pending: None,
            session: None,
            next_index: 0x4900_0001,
            tai64n_seq: 1,
            handshakes_initiated: 0,
            handshakes_established: 0,
            tx_packets: 0,
            rx_packets: 0,
            tx_keepalives: 0,
            rx_keepalives: 0,
            dropped_fail_closed: 0,
            dropped_allowed_ips: 0,
            dropped_auth: 0,
            dropped_replay: 0,
        }
    }

    pub const fn is_configured(&self) -> bool {
        !matches!(self.state, WgState::Unconfigured) && self.config.is_some()
    }

    pub const fn is_established(&self) -> bool {
        matches!(self.state, WgState::Established) && self.session.is_some()
    }

    pub const fn config(&self) -> Option<&WgConfig> {
        self.config.as_ref()
    }

    /// Loads a parsed WireGuard `.conf`. Enters `Configured` (still fail-closed until handshake).
    pub fn load_config(&mut self, cfg: WgConfig) {
        self.bring_down();
        self.config = Some(cfg);
        self.state = WgState::Configured;
    }

    /// Brings the tunnel down, zeroizing all config secrets, ephemeral keys, and session keys.
    pub fn bring_down(&mut self) {
        if let Some(ref mut c) = self.config {
            c.clear_secrets();
        }
        self.config = None;
        if let Some(ref mut p) = self.pending {
            p.zeroize();
        }
        self.pending = None;
        if let Some(ref mut s) = self.session {
            s.zeroize();
        }
        self.session = None;
        self.state = WgState::Unconfigured;
    }

    /// Returns a [`VpnPeerEndpoint`] for outer Ethernet+IPv4+UDP framing of WireGuard packets.
    pub fn outer_endpoint(
        &self,
        local_mac: [u8; 6],
        peer_mac: [u8; 6],
        local_ip: [u8; 4],
    ) -> Option<VpnPeerEndpoint> {
        let cfg = self.config.as_ref()?;
        Some(VpnPeerEndpoint {
            local_mac,
            peer_mac,
            local_ip,
            peer_ip: cfg.endpoint_ip,
            local_port: cfg.listen_port,
            peer_port: cfg.endpoint_port,
            key: [0u8; 32], // Unused for real WireGuard Noise_IK transport.
        })
    }

    /// Builds a 148-byte WireGuard Type 1 `HandshakeInitiation` message.
    ///
    /// Returns the assigned `local_index`. Does not drop an existing active session during
    /// rekey until the new handshake completes (or expires).
    pub fn initiate_handshake(
        &mut self,
        now_secs: u64,
        now_nanos: u32,
        ephemeral_priv: [u8; 32],
        out: &mut [u8; WG_HANDSHAKE_INIT_LEN],
    ) -> Result<u32, WgError> {
        let cfg = self.config.as_ref().ok_or(WgError::KillSwitch)?;
        if is_all_zero(&ephemeral_priv) {
            return Err(WgError::WeakKey);
        }
        let ephem_pub = x25519_public_key(&ephemeral_priv);
        if is_all_zero(&ephem_pub) {
            return Err(WgError::WeakKey);
        }

        let mut ck = noise_initial_chaining_key();
        let mut h = noise_initial_hash(&ck);
        h = blake2s_256_pair(&h, &cfg.peer_public_key);

        // Mix ephemeral public key.
        ck = kdf1(&ck, &ephem_pub);
        h = blake2s_256_pair(&h, &ephem_pub);

        // es = DH(E_i_priv, S_r_pub)
        let mut ss_es = x25519_dh(&ephemeral_priv, &cfg.peer_public_key).ok_or(WgError::WeakKey)?;
        let (ck1, mut k1) = kdf2(&ck, &ss_es);
        zeroize(&mut ss_es);
        ck = ck1;

        let mut enc_static = [0u8; 48];
        aead_seal(&k1, &[0u8; 12], &h, &cfg.public_key, &mut enc_static);
        zeroize(&mut k1);
        h = blake2s_256_pair(&h, &enc_static);

        // ss = DH(S_i_priv, S_r_pub)
        let mut ss_ss =
            x25519_dh(cfg.private_key(), &cfg.peer_public_key).ok_or(WgError::WeakKey)?;
        let (ck2, mut k2) = kdf2(&ck, &ss_ss);
        zeroize(&mut ss_ss);
        ck = ck2;

        // Strictly monotonic TAI64N timestamp.
        let nanos = (now_nanos.wrapping_add(self.tai64n_seq)) % 1_000_000_000;
        self.tai64n_seq = self.tai64n_seq.wrapping_add(1);
        let tai = encode_tai64n(now_secs, nanos);
        let mut enc_ts = [0u8; 28];
        aead_seal(&k2, &[0u8; 12], &h, &tai, &mut enc_ts);
        zeroize(&mut k2);
        h = blake2s_256_pair(&h, &enc_ts);

        let local_index = self.next_index;
        self.next_index = self.next_index.wrapping_add(1);
        if self.next_index == 0 {
            self.next_index = 1;
        }

        out.fill(0);
        out[0] = WG_MSG_HANDSHAKE_INIT;
        out[4..8].copy_from_slice(&local_index.to_le_bytes());
        out[8..40].copy_from_slice(&ephem_pub);
        out[40..88].copy_from_slice(&enc_static);
        out[88..116].copy_from_slice(&enc_ts);
        let mac1 = compute_mac1(&cfg.peer_public_key, &out[..116]);
        out[116..132].copy_from_slice(&mac1);
        // out[132..148] = mac2 (zero when no cookie active).

        if let Some(ref mut old) = self.pending {
            old.zeroize();
        }
        self.pending = Some(PendingHandshake {
            chaining_key: ck,
            hash: h,
            ephemeral_priv,
            local_index,
            started_at: now_secs,
        });
        if self.session.is_none() {
            self.state = WgState::HandshakeInitiated;
        } else if let Some(ref mut s) = self.session {
            s.rekey_triggered = true;
        }
        self.handshakes_initiated += 1;
        Ok(local_index)
    }

    /// Processes a 92-byte WireGuard Type 2 `HandshakeResponse`, deriving transport session keys
    /// and transitioning the session to [`WgState::Established`].
    ///
    /// Returns `(local_index, remote_index)`.
    pub fn handle_handshake_response(
        &mut self,
        msg: &[u8],
        now_secs: u64,
    ) -> Result<(u32, u32), WgError> {
        let cfg = self.config.as_ref().ok_or(WgError::KillSwitch)?;
        if msg.len() != WG_HANDSHAKE_RESP_LEN
            || msg[0] != WG_MSG_HANDSHAKE_RESP
            || msg[1..4] != [0, 0, 0]
        {
            self.dropped_auth += 1;
            return Err(WgError::InvalidMessage);
        }
        let expected_mac1 = compute_mac1(&cfg.public_key, &msg[..60]);
        if !ct_eq(&expected_mac1, &msg[60..76]) {
            self.dropped_auth += 1;
            return Err(WgError::BadMac1);
        }
        let pending = self.pending.ok_or(WgError::InvalidMessage)?;
        let remote_index = u32::from_le_bytes(msg[4..8].try_into().unwrap());
        let receiver_index = u32::from_le_bytes(msg[8..12].try_into().unwrap());
        if receiver_index != pending.local_index {
            self.dropped_auth += 1;
            return Err(WgError::InvalidMessage);
        }
        let mut ephem_r = [0u8; 32];
        ephem_r.copy_from_slice(&msg[12..44]);

        let mut ck = kdf1(&pending.chaining_key, &ephem_r);
        let mut h = blake2s_256_pair(&pending.hash, &ephem_r);

        // ee = DH(E_i_priv, E_r_pub)
        let mut ss_ee = x25519_dh(&pending.ephemeral_priv, &ephem_r).ok_or_else(|| {
            self.dropped_auth += 1;
            WgError::WeakKey
        })?;
        ck = kdf1(&ck, &ss_ee);
        zeroize(&mut ss_ee);

        // se = DH(S_i_priv, E_r_pub)
        let mut ss_se = x25519_dh(cfg.private_key(), &ephem_r).ok_or_else(|| {
            self.dropped_auth += 1;
            WgError::WeakKey
        })?;
        ck = kdf1(&ck, &ss_se);
        zeroize(&mut ss_se);

        // Mix PSK (zeros if unset).
        let (ck_psk, mut tau, mut k_empty) = kdf3(&ck, cfg.preshared_key());
        ck = ck_psk;
        h = blake2s_256_pair(&h, &tau);
        zeroize(&mut tau);

        let mut empty_out = [0u8; 0];
        let ok = aead_open(&k_empty, &[0u8; 12], &h, &msg[44..60], &mut empty_out);
        zeroize(&mut k_empty);
        if !ok {
            self.dropped_auth += 1;
            return Err(WgError::AuthFailed);
        }

        // Derive transport keys: Initiator sends with T1, receives with T2 (§5.4.5).
        let (tx_key, rx_key) = kdf2(&ck, &[]);
        zeroize(&mut ck);

        if let Some(ref mut p) = self.pending {
            p.zeroize();
        }
        self.pending = None;
        if let Some(ref mut old) = self.session {
            old.zeroize();
        }
        self.session = Some(TransportSession {
            tx_key,
            rx_key,
            local_index: pending.local_index,
            remote_index,
            tx_nonce: 0,
            rx_replay: WgReplayWindow::new(),
            created_at: now_secs,
            last_tx_at: now_secs,
            last_rx_at: now_secs,
            rekey_triggered: false,
        });
        self.state = WgState::Established;
        self.handshakes_established += 1;
        Ok((pending.local_index, remote_index))
    }

    /// Evaluates WireGuard handshake retry, persistent keepalive, rekey, and hard expiry timers.
    pub fn poll_timers(&mut self, now_secs: u64) -> WgTimerAction {
        let Some(cfg) = self.config else {
            return WgTimerAction::None;
        };
        if let Some(mut sess) = self.session {
            let age = now_secs.saturating_sub(sess.created_at);
            if age >= REJECT_AFTER_TIME_SECS || sess.tx_nonce >= REJECT_AFTER_MESSAGES {
                sess.zeroize();
                self.session = None;
                self.state = WgState::Configured;
                return WgTimerAction::SessionExpired;
            }
            if !sess.rekey_triggered
                && (age >= REKEY_AFTER_TIME_SECS || sess.tx_nonce >= REKEY_AFTER_MESSAGES)
            {
                if let Some(ref mut s) = self.session {
                    s.rekey_triggered = true;
                }
                return WgTimerAction::SendHandshakeInit;
            }
            if cfg.persistent_keepalive > 0 {
                let idle = now_secs.saturating_sub(sess.last_tx_at);
                if idle >= u64::from(cfg.persistent_keepalive) {
                    return WgTimerAction::SendKeepalive;
                }
            }
            if let Some(p) = self.pending
                && now_secs.saturating_sub(p.started_at) >= REKEY_TIMEOUT_SECS
            {
                return WgTimerAction::SendHandshakeInit;
            }
            return WgTimerAction::None;
        }
        match self.state {
            WgState::Configured => WgTimerAction::SendHandshakeInit,
            WgState::HandshakeInitiated => {
                if let Some(p) = self.pending {
                    if now_secs.saturating_sub(p.started_at) >= REKEY_TIMEOUT_SECS {
                        return WgTimerAction::SendHandshakeInit;
                    }
                } else {
                    return WgTimerAction::SendHandshakeInit;
                }
                WgTimerAction::None
            }
            WgState::Unconfigured | WgState::Established => WgTimerAction::None,
        }
    }

    /// Encrypts one raw IPv4 packet into a WireGuard Type 4 `TransportData` packet.
    ///
    /// Enforces fail-closed gating (unconfigured, handshake incomplete, session expired,
    /// counter exhausted) and `Peer.AllowedIPs` destination CIDR matching.
    pub fn encrypt_ipv4(
        &mut self,
        ipv4_pkt: &[u8],
        now_secs: u64,
        out: &mut [u8],
    ) -> Result<usize, WgError> {
        let Some(cfg) = self.config else {
            self.dropped_fail_closed += 1;
            return Err(WgError::KillSwitch);
        };
        if self.state != WgState::Established {
            self.dropped_fail_closed += 1;
            return Err(WgError::HandshakeIncomplete);
        }
        let Some(ref mut sess) = self.session else {
            self.dropped_fail_closed += 1;
            return Err(WgError::HandshakeIncomplete);
        };
        if now_secs.saturating_sub(sess.created_at) >= REJECT_AFTER_TIME_SECS
            || sess.tx_nonce >= REJECT_AFTER_MESSAGES
        {
            sess.zeroize();
            self.session = None;
            self.state = WgState::Configured;
            self.dropped_fail_closed += 1;
            return Err(WgError::SessionExpired);
        }
        if ipv4_pkt.len() < WG_IP_HLEN || (ipv4_pkt[0] >> 4) != 4 {
            return Err(WgError::InvalidInnerPacket);
        }
        if ipv4_pkt.len() > WG_MAX_INNER_IPV4 {
            return Err(WgError::Oversized);
        }
        let dst_ip = [ipv4_pkt[16], ipv4_pkt[17], ipv4_pkt[18], ipv4_pkt[19]];
        if !cfg.allows_ip(dst_ip) {
            self.dropped_allowed_ips += 1;
            return Err(WgError::AllowedIpsDenied);
        }
        let total = WG_TRANSPORT_HDR_LEN + ipv4_pkt.len() + WG_TAG_LEN;
        if out.len() < total {
            return Err(WgError::Oversized);
        }
        let counter = sess.tx_nonce;
        sess.tx_nonce += 1;
        sess.last_tx_at = now_secs;

        out[0..4].copy_from_slice(&[WG_MSG_TRANSPORT_DATA, 0, 0, 0]);
        out[4..8].copy_from_slice(&sess.remote_index.to_le_bytes());
        out[8..16].copy_from_slice(&counter.to_le_bytes());
        let nonce = tunnel_nonce(counter);
        aead_seal(
            &sess.tx_key,
            &nonce,
            &[],
            ipv4_pkt,
            &mut out[WG_TRANSPORT_HDR_LEN..total],
        );
        self.tx_packets += 1;
        Ok(total)
    }

    /// Builds an authenticated 32-byte empty Type 4 keepalive packet.
    pub fn build_keepalive(
        &mut self,
        now_secs: u64,
        out: &mut [u8; WG_KEEPALIVE_LEN],
    ) -> Result<usize, WgError> {
        if self.config.is_none() {
            return Err(WgError::KillSwitch);
        }
        if self.state != WgState::Established {
            return Err(WgError::HandshakeIncomplete);
        }
        let sess = self.session.as_mut().ok_or(WgError::HandshakeIncomplete)?;
        if now_secs.saturating_sub(sess.created_at) >= REJECT_AFTER_TIME_SECS
            || sess.tx_nonce >= REJECT_AFTER_MESSAGES
        {
            sess.zeroize();
            self.session = None;
            self.state = WgState::Configured;
            return Err(WgError::SessionExpired);
        }
        let counter = sess.tx_nonce;
        sess.tx_nonce += 1;
        sess.last_tx_at = now_secs;

        out[0..4].copy_from_slice(&[WG_MSG_TRANSPORT_DATA, 0, 0, 0]);
        out[4..8].copy_from_slice(&sess.remote_index.to_le_bytes());
        out[8..16].copy_from_slice(&counter.to_le_bytes());
        let nonce = tunnel_nonce(counter);
        aead_seal(
            &sess.tx_key,
            &nonce,
            &[],
            &[],
            &mut out[WG_TRANSPORT_HDR_LEN..WG_KEEPALIVE_LEN],
        );
        self.tx_keepalives += 1;
        Ok(WG_KEEPALIVE_LEN)
    }

    /// Decrypts a WireGuard Type 4 `TransportData` packet into `ipv4_out`.
    ///
    /// Verifies session state, receiver index, 2048-bit sliding replay window, Poly1305 AEAD,
    /// and `Peer.AllowedIPs` cryptokey routing on the recovered IPv4 source address.
    /// Returns `Ok(0)` for authenticated empty keepalive packets.
    pub fn decrypt_ipv4(
        &mut self,
        wg_pkt: &[u8],
        now_secs: u64,
        ipv4_out: &mut [u8],
    ) -> Result<usize, WgError> {
        let Some(cfg) = self.config else {
            self.dropped_fail_closed += 1;
            return Err(WgError::KillSwitch);
        };
        if self.state != WgState::Established {
            self.dropped_fail_closed += 1;
            return Err(WgError::HandshakeIncomplete);
        }
        let Some(ref mut sess) = self.session else {
            self.dropped_fail_closed += 1;
            return Err(WgError::HandshakeIncomplete);
        };
        if now_secs.saturating_sub(sess.created_at) >= REJECT_AFTER_TIME_SECS {
            sess.zeroize();
            self.session = None;
            self.state = WgState::Configured;
            self.dropped_fail_closed += 1;
            return Err(WgError::SessionExpired);
        }
        if wg_pkt.len() < WG_KEEPALIVE_LEN
            || wg_pkt[0] != WG_MSG_TRANSPORT_DATA
            || wg_pkt[1..4] != [0, 0, 0]
        {
            self.dropped_auth += 1;
            return Err(WgError::InvalidMessage);
        }
        let recv_idx = u32::from_le_bytes(wg_pkt[4..8].try_into().unwrap());
        if recv_idx != sess.local_index {
            self.dropped_auth += 1;
            return Err(WgError::InvalidMessage);
        }
        let counter = u64::from_le_bytes(wg_pkt[8..16].try_into().unwrap());
        if !sess.rx_replay.would_accept(counter) {
            self.dropped_replay += 1;
            return Err(WgError::Replay);
        }
        let ct = &wg_pkt[WG_TRANSPORT_HDR_LEN..];
        let pt_len = ct.len() - WG_TAG_LEN;
        if pt_len > WG_MAX_INNER_IPV4 || ipv4_out.len() < pt_len {
            return Err(WgError::Oversized);
        }
        let nonce = tunnel_nonce(counter);
        if !aead_open(&sess.rx_key, &nonce, &[], ct, &mut ipv4_out[..pt_len]) {
            self.dropped_auth += 1;
            return Err(WgError::AuthFailed);
        }
        sess.rx_replay.accept(counter);
        sess.last_rx_at = now_secs;

        if pt_len == 0 {
            self.rx_keepalives += 1;
            return Ok(0);
        }
        if pt_len < WG_IP_HLEN || (ipv4_out[0] >> 4) != 4 {
            return Err(WgError::InvalidInnerPacket);
        }
        let ip_total = usize::from(u16::from_be_bytes([ipv4_out[2], ipv4_out[3]]));
        let actual_len = if ip_total >= WG_IP_HLEN && ip_total <= pt_len {
            ip_total
        } else {
            pt_len
        };
        let src_ip = [ipv4_out[12], ipv4_out[13], ipv4_out[14], ipv4_out[15]];
        if !cfg.allows_ip(src_ip) {
            self.dropped_allowed_ips += 1;
            return Err(WgError::AllowedIpsDenied);
        }
        self.rx_packets += 1;
        Ok(actual_len)
    }

    /// Encapsulates an L2 Ethernet frame containing an IPv4 packet from `NetSwitch`:
    /// strips the Ethernet header, checks `AllowedIPs` on `dst_ip`, rewrites `src_ip` from
    /// `uplink_ip` to `config.address.addr` (recomputing IPv4+L4 checksums), and seals into a
    /// Type 4 WireGuard packet.
    pub fn encap_eth_ipv4(
        &mut self,
        eth_frame: &[u8],
        uplink_ip: [u8; 4],
        now_secs: u64,
        wg_out: &mut [u8],
    ) -> Result<usize, WgError> {
        let Some(cfg) = self.config else {
            self.dropped_fail_closed += 1;
            return Err(WgError::KillSwitch);
        };
        if eth_frame.len() < WG_ETH_HLEN + WG_IP_HLEN {
            return Err(WgError::InvalidInnerPacket);
        }
        if u16::from_be_bytes([eth_frame[12], eth_frame[13]]) != 0x0800 {
            return Err(WgError::InvalidInnerPacket);
        }
        let raw_ip = &eth_frame[WG_ETH_HLEN..];
        let ip_len = usize::from(u16::from_be_bytes([raw_ip[2], raw_ip[3]]));
        if ip_len < WG_IP_HLEN || ip_len > raw_ip.len() || ip_len > WG_MAX_INNER_IPV4 {
            return Err(WgError::InvalidInnerPacket);
        }
        let mut ip_buf = [0u8; WG_MAX_INNER_IPV4];
        ip_buf[..ip_len].copy_from_slice(&raw_ip[..ip_len]);
        let src_ip = [ip_buf[12], ip_buf[13], ip_buf[14], ip_buf[15]];
        if src_ip == uplink_ip && cfg.address.addr != uplink_ip {
            rewrite_ipv4_addr(&mut ip_buf[..ip_len], true, cfg.address.addr);
        }
        self.encrypt_ipv4(&ip_buf[..ip_len], now_secs, wg_out)
    }

    /// Decapsulates a Type 4 WireGuard packet back into an L2 Ethernet+IPv4 frame for
    /// `NetSwitch::ingress(PORT_UPLINK, ...)`: decrypts + checks replay & `AllowedIPs`,
    /// rewrites `dst_ip` from `config.address.addr` to `uplink_ip`, and prepends Ethernet header.
    /// Returns `Ok(0)` for authenticated empty keepalive packets.
    pub fn decap_eth_ipv4(
        &mut self,
        wg_pkt: &[u8],
        local_mac: [u8; 6],
        peer_mac: [u8; 6],
        uplink_ip: [u8; 4],
        now_secs: u64,
        eth_out: &mut [u8],
    ) -> Result<usize, WgError> {
        let cfg_addr = self.config.map(|c| c.address.addr).unwrap_or([0; 4]);
        let mut ip_buf = [0u8; WG_MAX_INNER_IPV4];
        let ip_len = self.decrypt_ipv4(wg_pkt, now_secs, &mut ip_buf)?;
        if ip_len == 0 {
            return Ok(0);
        }
        let dst_ip = [ip_buf[16], ip_buf[17], ip_buf[18], ip_buf[19]];
        if dst_ip == cfg_addr && cfg_addr != uplink_ip {
            rewrite_ipv4_addr(&mut ip_buf[..ip_len], false, uplink_ip);
        }
        let total = WG_ETH_HLEN + ip_len;
        if eth_out.len() < total {
            return Err(WgError::Oversized);
        }
        eth_out[0..6].copy_from_slice(&local_mac);
        eth_out[6..12].copy_from_slice(&peer_mac);
        eth_out[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
        eth_out[WG_ETH_HLEN..total].copy_from_slice(&ip_buf[..ip_len]);
        Ok(total)
    }
}

// ---------------------------------------------------------------------------
// WireGuard Peer Responder (Noise_IKpsk2 Responder for host tests & QEMU peer)
// ---------------------------------------------------------------------------

/// WireGuard `Noise_IKpsk2` peer responder state machine.
pub struct WgResponder {
    private_key: [u8; 32],
    pub public_key: [u8; 32],
    pub peer_public_key: [u8; 32],
    preshared_key: [u8; 32],
    pub allowed_ips: [CidrV4; WG_MAX_ALLOWED_IPS],
    pub allowed_ips_len: usize,
    last_tai64n: [u8; 12],
    has_last_tai64n: bool,
    next_index: u32,
    session: Option<TransportSession>,
}

impl WgResponder {
    pub fn new(
        private_key: [u8; 32],
        peer_public_key: [u8; 32],
        preshared_key: [u8; 32],
        allowed_ip: CidrV4,
    ) -> Self {
        let mut allowed_ips = [CidrV4::ZERO; WG_MAX_ALLOWED_IPS];
        allowed_ips[0] = allowed_ip;
        Self {
            private_key,
            public_key: x25519_public_key(&private_key),
            peer_public_key,
            preshared_key,
            allowed_ips,
            allowed_ips_len: 1,
            last_tai64n: [0u8; 12],
            has_last_tai64n: false,
            next_index: 0x5200_0001,
            session: None,
        }
    }

    pub const fn is_established(&self) -> bool {
        self.session.is_some()
    }

    fn allows_ip(&self, ip: [u8; 4]) -> bool {
        let mut i = 0;
        while i < self.allowed_ips_len {
            if self.allowed_ips[i].matches(ip) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Processes a 148-byte Type 1 `HandshakeInitiation`, validates `mac1`, static key, and
    /// strictly monotonic TAI64N timestamp, derives session keys, and writes the 92-byte
    /// Type 2 `HandshakeResponse` to `resp_out`.
    pub fn handle_handshake_init(
        &mut self,
        msg: &[u8],
        ephemeral_priv: [u8; 32],
        resp_out: &mut [u8; WG_HANDSHAKE_RESP_LEN],
    ) -> Result<(u32, u32), WgError> {
        if msg.len() != WG_HANDSHAKE_INIT_LEN
            || msg[0] != WG_MSG_HANDSHAKE_INIT
            || msg[1..4] != [0, 0, 0]
        {
            return Err(WgError::InvalidMessage);
        }
        let expected_mac1 = compute_mac1(&self.public_key, &msg[..116]);
        if !ct_eq(&expected_mac1, &msg[116..132]) {
            return Err(WgError::BadMac1);
        }

        let initiator_index = u32::from_le_bytes(msg[4..8].try_into().unwrap());
        let mut ephem_i = [0u8; 32];
        ephem_i.copy_from_slice(&msg[8..40]);

        let mut ck = noise_initial_chaining_key();
        let mut h = noise_initial_hash(&ck);
        h = blake2s_256_pair(&h, &self.public_key);

        ck = kdf1(&ck, &ephem_i);
        h = blake2s_256_pair(&h, &ephem_i);

        // es = DH(S_r_priv, E_i_pub)
        let mut ss_es = x25519_dh(&self.private_key, &ephem_i).ok_or(WgError::WeakKey)?;
        let (ck1, mut k1) = kdf2(&ck, &ss_es);
        zeroize(&mut ss_es);
        ck = ck1;

        let mut static_i = [0u8; 32];
        let ok_static = aead_open(&k1, &[0u8; 12], &h, &msg[40..88], &mut static_i);
        zeroize(&mut k1);
        if !ok_static || !ct_eq(&static_i, &self.peer_public_key) {
            return Err(WgError::AuthFailed);
        }
        h = blake2s_256_pair(&h, &msg[40..88]);

        // ss = DH(S_r_priv, S_i_pub)
        let mut ss_ss = x25519_dh(&self.private_key, &static_i).ok_or(WgError::WeakKey)?;
        let (ck2, mut k2) = kdf2(&ck, &ss_ss);
        zeroize(&mut ss_ss);
        ck = ck2;

        let mut tai64n = [0u8; 12];
        let ok_ts = aead_open(&k2, &[0u8; 12], &h, &msg[88..116], &mut tai64n);
        zeroize(&mut k2);
        if !ok_ts {
            return Err(WgError::AuthFailed);
        }
        if self.has_last_tai64n && tai64n <= self.last_tai64n {
            return Err(WgError::Replay);
        }
        h = blake2s_256_pair(&h, &msg[88..116]);

        // Generate responder ephemeral keypair and complete Noise_IKpsk2 response.
        if is_all_zero(&ephemeral_priv) {
            return Err(WgError::WeakKey);
        }
        let ephem_r = x25519_public_key(&ephemeral_priv);
        if is_all_zero(&ephem_r) {
            return Err(WgError::WeakKey);
        }

        ck = kdf1(&ck, &ephem_r);
        h = blake2s_256_pair(&h, &ephem_r);

        // ee = DH(E_r_priv, E_i_pub)
        let mut ss_ee = x25519_dh(&ephemeral_priv, &ephem_i).ok_or(WgError::WeakKey)?;
        ck = kdf1(&ck, &ss_ee);
        zeroize(&mut ss_ee);

        // se = DH(E_r_priv, S_i_pub)
        let mut ss_se = x25519_dh(&ephemeral_priv, &static_i).ok_or(WgError::WeakKey)?;
        ck = kdf1(&ck, &ss_se);
        zeroize(&mut ss_se);

        // Mix PSK.
        let (ck_psk, mut tau, mut k_empty) = kdf3(&ck, &self.preshared_key);
        ck = ck_psk;
        h = blake2s_256_pair(&h, &tau);
        zeroize(&mut tau);

        let mut enc_nothing = [0u8; 16];
        aead_seal(&k_empty, &[0u8; 12], &h, &[], &mut enc_nothing);
        zeroize(&mut k_empty);

        let local_index = self.next_index;
        self.next_index = self.next_index.wrapping_add(1);
        if self.next_index == 0 {
            self.next_index = 1;
        }

        resp_out.fill(0);
        resp_out[0] = WG_MSG_HANDSHAKE_RESP;
        resp_out[4..8].copy_from_slice(&local_index.to_le_bytes());
        resp_out[8..12].copy_from_slice(&initiator_index.to_le_bytes());
        resp_out[12..44].copy_from_slice(&ephem_r);
        resp_out[44..60].copy_from_slice(&enc_nothing);
        let mac1 = compute_mac1(&static_i, &resp_out[..60]);
        resp_out[60..76].copy_from_slice(&mac1);

        // Responder receives with T1, sends with T2 (§5.4.5).
        let (rx_key, tx_key) = kdf2(&ck, &[]);
        zeroize(&mut ck);

        self.last_tai64n = tai64n;
        self.has_last_tai64n = true;
        if let Some(ref mut old) = self.session {
            old.zeroize();
        }
        self.session = Some(TransportSession {
            tx_key,
            rx_key,
            local_index,
            remote_index: initiator_index,
            tx_nonce: 0,
            rx_replay: WgReplayWindow::new(),
            created_at: 0,
            last_tx_at: 0,
            last_rx_at: 0,
            rekey_triggered: false,
        });
        Ok((local_index, initiator_index))
    }

    /// Decrypts a Type 4 `TransportData` packet from the initiator.
    pub fn decrypt_ipv4(&mut self, wg_pkt: &[u8], ipv4_out: &mut [u8]) -> Result<usize, WgError> {
        let sess = self.session.as_mut().ok_or(WgError::HandshakeIncomplete)?;
        if wg_pkt.len() < WG_KEEPALIVE_LEN
            || wg_pkt[0] != WG_MSG_TRANSPORT_DATA
            || wg_pkt[1..4] != [0, 0, 0]
        {
            return Err(WgError::InvalidMessage);
        }
        let recv_idx = u32::from_le_bytes(wg_pkt[4..8].try_into().unwrap());
        if recv_idx != sess.local_index {
            return Err(WgError::InvalidMessage);
        }
        let counter = u64::from_le_bytes(wg_pkt[8..16].try_into().unwrap());
        if !sess.rx_replay.would_accept(counter) {
            return Err(WgError::Replay);
        }
        let ct = &wg_pkt[WG_TRANSPORT_HDR_LEN..];
        let pt_len = ct.len() - WG_TAG_LEN;
        if pt_len > WG_MAX_INNER_IPV4 || ipv4_out.len() < pt_len {
            return Err(WgError::Oversized);
        }
        let nonce = tunnel_nonce(counter);
        if !aead_open(&sess.rx_key, &nonce, &[], ct, &mut ipv4_out[..pt_len]) {
            return Err(WgError::AuthFailed);
        }
        sess.rx_replay.accept(counter);
        if pt_len == 0 {
            return Ok(0);
        }
        if pt_len < WG_IP_HLEN || (ipv4_out[0] >> 4) != 4 {
            return Err(WgError::InvalidInnerPacket);
        }
        let src_ip = [ipv4_out[12], ipv4_out[13], ipv4_out[14], ipv4_out[15]];
        if !self.allows_ip(src_ip) {
            return Err(WgError::AllowedIpsDenied);
        }
        Ok(pt_len)
    }

    /// Encrypts a raw IPv4 reply packet into a Type 4 `TransportData` packet for the initiator.
    pub fn encrypt_ipv4(&mut self, ipv4_pkt: &[u8], out: &mut [u8]) -> Result<usize, WgError> {
        let sess = self.session.as_mut().ok_or(WgError::HandshakeIncomplete)?;
        if ipv4_pkt.len() > WG_MAX_INNER_IPV4 {
            return Err(WgError::Oversized);
        }
        let total = WG_TRANSPORT_HDR_LEN + ipv4_pkt.len() + WG_TAG_LEN;
        if out.len() < total {
            return Err(WgError::Oversized);
        }
        let counter = sess.tx_nonce;
        sess.tx_nonce += 1;

        out[0..4].copy_from_slice(&[WG_MSG_TRANSPORT_DATA, 0, 0, 0]);
        out[4..8].copy_from_slice(&sess.remote_index.to_le_bytes());
        out[8..16].copy_from_slice(&counter.to_le_bytes());
        let nonce = tunnel_nonce(counter);
        aead_seal(
            &sess.tx_key,
            &nonce,
            &[],
            ipv4_pkt,
            &mut out[WG_TRANSPORT_HDR_LEN..total],
        );
        Ok(total)
    }
}

// ---------------------------------------------------------------------------
// IPv4 / L4 Checksum Rewrite & Raw IPv4 UDP Reply Helpers
// ---------------------------------------------------------------------------

fn ones_checksum(data: &[u8], mut sum: u32) -> u16 {
    let mut i = 0;
    while i + 1 < data.len() {
        sum += u32::from(u16::from_be_bytes([data[i], data[i + 1]]));
        i += 2;
    }
    if i < data.len() {
        sum += u32::from(data[i]) << 8;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn l4_ipv4_checksum(src_ip: [u8; 4], dst_ip: [u8; 4], proto: u8, l4: &[u8]) -> u16 {
    let mut pseudo = [0u8; 12];
    pseudo[0..4].copy_from_slice(&src_ip);
    pseudo[4..8].copy_from_slice(&dst_ip);
    pseudo[9] = proto;
    pseudo[10..12].copy_from_slice(&(l4.len() as u16).to_be_bytes());
    let mut sum = 0u32;
    for c in pseudo.chunks_exact(2) {
        sum += u32::from(u16::from_be_bytes([c[0], c[1]]));
    }
    ones_checksum(l4, sum)
}

/// Rewrites either the source (`is_src = true`) or destination IPv4 address in a raw IPv4
/// packet, recomputing the IPv4 header checksum and TCP/UDP checksum cleanly.
pub fn rewrite_ipv4_addr(ipv4: &mut [u8], is_src: bool, new_ip: [u8; 4]) {
    if ipv4.len() < WG_IP_HLEN || (ipv4[0] >> 4) != 4 {
        return;
    }
    let ihl = usize::from(ipv4[0] & 0x0F) * 4;
    if ihl < WG_IP_HLEN || ihl > ipv4.len() {
        return;
    }
    let ip_total = usize::from(u16::from_be_bytes([ipv4[2], ipv4[3]])).min(ipv4.len());
    if ip_total < ihl {
        return;
    }
    if is_src {
        ipv4[12..16].copy_from_slice(&new_ip);
    } else {
        ipv4[16..20].copy_from_slice(&new_ip);
    }
    // Recompute IPv4 header checksum.
    ipv4[10] = 0;
    ipv4[11] = 0;
    let csum = ones_checksum(&ipv4[..ihl], 0);
    ipv4[10..12].copy_from_slice(&csum.to_be_bytes());

    let proto = ipv4[9];
    let src_ip = [ipv4[12], ipv4[13], ipv4[14], ipv4[15]];
    let dst_ip = [ipv4[16], ipv4[17], ipv4[18], ipv4[19]];
    let l4 = &mut ipv4[ihl..ip_total];
    if proto == 17 && l4.len() >= WG_UDP_HLEN {
        // UDP checksum (0x0000 means disabled, else recompute with 0 -> 0xFFFF).
        let ulen = usize::from(u16::from_be_bytes([l4[4], l4[5]])).min(l4.len());
        if ulen >= WG_UDP_HLEN && (l4[6] != 0 || l4[7] != 0) {
            l4[6] = 0;
            l4[7] = 0;
            let u = l4_ipv4_checksum(src_ip, dst_ip, 17, &l4[..ulen]);
            let u = if u == 0 { 0xFFFF } else { u };
            l4[6..8].copy_from_slice(&u.to_be_bytes());
        }
    } else if proto == 6 && l4.len() >= 20 {
        // TCP checksum.
        l4[16] = 0;
        l4[17] = 0;
        let t = l4_ipv4_checksum(src_ip, dst_ip, 6, l4);
        l4[16..18].copy_from_slice(&t.to_be_bytes());
    }
}

/// Builds a raw IPv4 + UDP reply packet in `out_ipv4` by swapping src/dst IPs and UDP ports
/// from `req_ipv4` and writing `reply_payload` with fresh IPv4 and UDP checksums.
pub fn build_inner_ipv4_udp_reply(
    req_ipv4: &[u8],
    reply_payload: &[u8],
    out_ipv4: &mut [u8],
) -> Option<usize> {
    if req_ipv4.len() < WG_IP_HLEN + WG_UDP_HLEN || (req_ipv4[0] >> 4) != 4 || req_ipv4[9] != 17 {
        return None;
    }
    let rihl = usize::from(req_ipv4[0] & 0x0F) * 4;
    if rihl < WG_IP_HLEN || req_ipv4.len() < rihl + WG_UDP_HLEN {
        return None;
    }
    let rudp = &req_ipv4[rihl..];
    let req_sport = u16::from_be_bytes([rudp[0], rudp[1]]);
    let req_dport = u16::from_be_bytes([rudp[2], rudp[3]]);
    let req_src_ip = [req_ipv4[12], req_ipv4[13], req_ipv4[14], req_ipv4[15]];
    let req_dst_ip = [req_ipv4[16], req_ipv4[17], req_ipv4[18], req_ipv4[19]];

    let udp_len = WG_UDP_HLEN + reply_payload.len();
    let ip_len = WG_IP_HLEN + udp_len;
    if ip_len > out_ipv4.len() || ip_len > u16::MAX as usize {
        return None;
    }

    let ip = &mut out_ipv4[..WG_IP_HLEN];
    ip.fill(0);
    ip[0] = 0x45;
    ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
    ip[8] = 64;
    ip[9] = 17;
    ip[12..16].copy_from_slice(&req_dst_ip);
    ip[16..20].copy_from_slice(&req_src_ip);
    let ip_csum = ones_checksum(ip, 0);
    ip[10..12].copy_from_slice(&ip_csum.to_be_bytes());

    let udp = &mut out_ipv4[WG_IP_HLEN..ip_len];
    udp[0..2].copy_from_slice(&req_dport.to_be_bytes());
    udp[2..4].copy_from_slice(&req_sport.to_be_bytes());
    udp[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    udp[6..8].fill(0);
    udp[WG_UDP_HLEN..].copy_from_slice(reply_payload);
    let u = l4_ipv4_checksum(req_dst_ip, req_src_ip, 17, udp);
    let u = if u == 0 { 0xFFFF } else { u };
    udp[6..8].copy_from_slice(&u.to_be_bytes());
    Some(ip_len)
}

// ---------------------------------------------------------------------------
// Deterministic Local-SLIRP Peer Profile Material (for QEMU `UdpTunnelTerminator`)
// ---------------------------------------------------------------------------
//
// Used ONLY when `dom0` builds a `.conf` for the local QEMU SLIRP `UdpTunnelTerminator`
// (`bootfile=wg:<port>`) when no operator `.conf` was explicitly loaded via `vpn-conf`.
// Both sides still perform a full Curve25519 + BLAKE2s + ChaCha20-Poly1305 Noise_IKpsk2
// handshake using standard `.conf` parsing — never a static pre-shared session key.

/// Initiator static private key for the built-in local QEMU SLIRP WireGuard peer profile.
pub const LOCAL_PEER_CLIENT_PRIV: [u8; 32] = [
    0x48, 0x56, 0x4f, 0x53, 0x49, 0x4e, 0x49, 0x54, 0x2d, 0x4b, 0x45, 0x59, 0x2d, 0x42, 0x34, 0x39,
    0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xf0, 0x42,
];

/// Responder static private key for `xtask`'s local QEMU `UdpTunnelTerminator`.
pub const LOCAL_PEER_SERVER_PRIV: [u8; 32] = [
    0x48, 0x56, 0x4f, 0x53, 0x50, 0x45, 0x45, 0x52, 0x2d, 0x4b, 0x45, 0x59, 0x2d, 0x42, 0x34, 0x39,
    0xa1, 0xb2, 0xc3, 0xd4, 0xe5, 0xf6, 0x07, 0x18, 0x29, 0x3a, 0x4b, 0x5c, 0x6d, 0x7e, 0x8f, 0x51,
];

/// Optional PresharedKey for the built-in local QEMU SLIRP WireGuard peer profile.
pub const LOCAL_PEER_PSK: [u8; 32] = [
    0x77, 0x67, 0x2d, 0x70, 0x73, 0x6b, 0x2d, 0x68, 0x76, 0x6f, 0x73, 0x2d, 0x62, 0x34, 0x39, 0x21,
    0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef,
];

/// Default tunnel interface address used for the built-in local QEMU SLIRP `.conf` profile.
pub const LOCAL_PEER_CLIENT_ADDR: [u8; 4] = [10, 66, 0, 2];

/// Formats a standard WireGuard `.conf` text for the local SLIRP `UdpTunnelTerminator`
/// (`endpoint_ip:endpoint_port`) into `buf`, returning the populated `&str`.
pub fn format_local_slirp_conf(
    endpoint_ip: [u8; 4],
    endpoint_port: u16,
    buf: &mut [u8; 512],
) -> Option<&str> {
    struct SliceWriter<'a> {
        buf: &'a mut [u8],
        len: usize,
    }
    impl fmt::Write for SliceWriter<'_> {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let b = s.as_bytes();
            if self.len + b.len() > self.buf.len() {
                return Err(fmt::Error);
            }
            self.buf[self.len..self.len + b.len()].copy_from_slice(b);
            self.len += b.len();
            Ok(())
        }
    }
    let priv_b64 = encode_base64_32(&LOCAL_PEER_CLIENT_PRIV);
    let peer_pub = x25519_public_key(&LOCAL_PEER_SERVER_PRIV);
    let peer_pub_b64 = encode_base64_32(&peer_pub);
    let psk_b64 = encode_base64_32(&LOCAL_PEER_PSK);
    let mut w = SliceWriter { buf, len: 0 };
    use fmt::Write as _;
    writeln!(w, "[Interface]").ok()?;
    writeln!(w, "PrivateKey = {}", core::str::from_utf8(&priv_b64).ok()?).ok()?;
    writeln!(
        w,
        "Address = {}.{}.{}.{}/32",
        LOCAL_PEER_CLIENT_ADDR[0],
        LOCAL_PEER_CLIENT_ADDR[1],
        LOCAL_PEER_CLIENT_ADDR[2],
        LOCAL_PEER_CLIENT_ADDR[3],
    )
    .ok()?;
    writeln!(w, "DNS = 10.0.2.3").ok()?;
    writeln!(w, "[Peer]").ok()?;
    writeln!(
        w,
        "PublicKey = {}",
        core::str::from_utf8(&peer_pub_b64).ok()?
    )
    .ok()?;
    writeln!(w, "PresharedKey = {}", core::str::from_utf8(&psk_b64).ok()?).ok()?;
    writeln!(
        w,
        "Endpoint = {}.{}.{}.{}:{}",
        endpoint_ip[0], endpoint_ip[1], endpoint_ip[2], endpoint_ip[3], endpoint_port
    )
    .ok()?;
    writeln!(w, "AllowedIPs = 0.0.0.0/0").ok()?;
    writeln!(w, "PersistentKeepalive = 25").ok()?;
    let n = w.len;
    core::str::from_utf8(&buf[..n]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::fmt::Write as _;

    struct StackStr<const N: usize> {
        buf: [u8; N],
        len: usize,
    }

    impl<const N: usize> StackStr<N> {
        fn new() -> Self {
            Self {
                buf: [0u8; N],
                len: 0,
            }
        }
        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.buf[..self.len]).unwrap()
        }
    }

    impl<const N: usize> core::fmt::Write for StackStr<N> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let b = s.as_bytes();
            if self.len + b.len() > N {
                return Err(core::fmt::Error);
            }
            self.buf[self.len..self.len + b.len()].copy_from_slice(b);
            self.len += b.len();
            Ok(())
        }
    }

    fn hex_to_32(hex: &str) -> [u8; 32] {
        assert_eq!(hex.len(), 64);
        let mut out = [0u8; 32];
        let b = hex.as_bytes();
        for i in 0..32 {
            let hi = (b[i * 2] as char).to_digit(16).unwrap() as u8;
            let lo = (b[i * 2 + 1] as char).to_digit(16).unwrap() as u8;
            out[i] = (hi << 4) | lo;
        }
        out
    }

    fn build_ipv4_udp(
        src: [u8; 4],
        dst: [u8; 4],
        sport: u16,
        dport: u16,
        payload: &[u8],
    ) -> [u8; 256] {
        let udp_len = WG_UDP_HLEN + payload.len();
        let ip_len = WG_IP_HLEN + udp_len;
        let mut pkt = [0u8; 256];
        pkt[0] = 0x45;
        pkt[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
        pkt[8] = 64;
        pkt[9] = 17;
        pkt[12..16].copy_from_slice(&src);
        pkt[16..20].copy_from_slice(&dst);
        let csum = ones_checksum(&pkt[..WG_IP_HLEN], 0);
        pkt[10..12].copy_from_slice(&csum.to_be_bytes());
        let udp = &mut pkt[WG_IP_HLEN..ip_len];
        udp[0..2].copy_from_slice(&sport.to_be_bytes());
        udp[2..4].copy_from_slice(&dport.to_be_bytes());
        udp[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
        udp[WG_UDP_HLEN..].copy_from_slice(payload);
        let u = l4_ipv4_checksum(src, dst, 17, udp);
        let u = if u == 0 { 0xFFFF } else { u };
        udp[6..8].copy_from_slice(&u.to_be_bytes());
        pkt
    }

    #[test]
    fn blake2s_rfc7693_vectors() {
        // RFC 7693 Appendix B: BLAKE2s-256("abc")
        let h_abc = blake2s_256(b"abc");
        assert_eq!(
            h_abc,
            hex_to_32("508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982")
        );
        // Empty string BLAKE2s-256("")
        let h_empty = blake2s_256(b"");
        assert_eq!(
            h_empty,
            hex_to_32("69217a3079908094e11121d042354a7c1f55b6482ca1a51e1b250dfd1ed0eef9")
        );
        // Exact 64-byte block boundary test (streaming == single shot).
        let msg = [0x5au8; 128];
        let mut s = Blake2s::new(32, &[]);
        s.update(&msg[..37]);
        s.update(&msg[37..64]);
        s.update(&msg[64..]);
        let mut out = [0u8; 32];
        s.finalize(&mut out);
        assert_eq!(out, blake2s_256(&msg));

        // Keyed BLAKE2s-128 deterministic & sensitive to key.
        let k1 = [0x11u8; 32];
        let k2 = [0x22u8; 32];
        let m1 = blake2s_128_keyed(&k1, b"wireguard-mac1");
        let m2 = blake2s_128_keyed(&k2, b"wireguard-mac1");
        assert_ne!(m1, m2);
        assert_eq!(m1, blake2s_128_keyed(&k1, b"wireguard-mac1"));
    }

    #[test]
    fn x25519_rfc7748_vectors() {
        // RFC 7748 §5.2 test vector 1
        let s1 = hex_to_32("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
        let u1 = hex_to_32("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
        let e1 = hex_to_32("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552");
        assert_eq!(x25519(&s1, &u1), e1);

        // RFC 7748 §5.2 test vector 2
        let s2 = hex_to_32("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d");
        let u2 = hex_to_32("e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493");
        let e2 = hex_to_32("95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957");
        assert_eq!(x25519(&s2, &u2), e2);

        // RFC 7748 §6.1 Diffie-Hellman test vector
        let alice_priv =
            hex_to_32("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let alice_pub =
            hex_to_32("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let bob_priv =
            hex_to_32("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let bob_pub = hex_to_32("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let shared = hex_to_32("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        assert_eq!(x25519_public_key(&alice_priv), alice_pub);
        assert_eq!(x25519_public_key(&bob_priv), bob_pub);
        assert_eq!(x25519_dh(&alice_priv, &bob_pub), Some(shared));
        assert_eq!(x25519_dh(&bob_priv, &alice_pub), Some(shared));

        // Low-order point (all-zero u) must return None.
        assert_eq!(x25519_dh(&alice_priv, &[0u8; 32]), None);
    }

    #[test]
    fn wg_conf_parser_valid_redacted_and_errors() {
        let priv_b64 = encode_base64_32(&LOCAL_PEER_CLIENT_PRIV);
        let pub_b64 = encode_base64_32(&x25519_public_key(&LOCAL_PEER_SERVER_PRIV));
        let psk_b64 = encode_base64_32(&LOCAL_PEER_PSK);
        let priv_s = core::str::from_utf8(&priv_b64).unwrap();
        let pub_s = core::str::from_utf8(&pub_b64).unwrap();
        let psk_s = core::str::from_utf8(&psk_b64).unwrap();

        let mut full_conf = StackStr::<512>::new();
        let _ = write!(
            full_conf,
            "# WireGuard profile\n\
             [Interface]\n\
             PrivateKey = {priv_s} # inline comment\n\
             Address = 10.66.0.2/32, fd00::2/128\n\
             DNS = 10.0.2.3, 1.1.1.1\n\
             ListenPort = 51821\n\
             MTU = 1420\n\
             \n\
             [Peer]\n\
             PublicKey = {pub_s}\n\
             PresharedKey = {psk_s}\n\
             Endpoint = 203.0.113.2:51820\n\
             AllowedIPs = 10.66.0.0/24, 203.0.113.10/32\n\
             PersistentKeepalive = 25\n"
        );
        let cfg = parse_wg_conf(full_conf.as_str()).expect("valid full .conf");
        assert_eq!(
            cfg.address,
            CidrV4 {
                addr: [10, 66, 0, 2],
                prefix: 32
            }
        );
        assert_eq!(cfg.listen_port, 51821);
        assert_eq!(cfg.mtu, Some(1420));
        assert_eq!(cfg.dns_len, 2);
        assert_eq!(cfg.dns[0], [10, 0, 2, 3]);
        assert_eq!(cfg.dns[1], [1, 1, 1, 1]);
        assert!(cfg.has_preshared_key);
        assert_eq!(cfg.endpoint_ip, [203, 0, 113, 2]);
        assert_eq!(cfg.endpoint_port, 51820);
        assert_eq!(cfg.allowed_ips_len, 2);
        assert_eq!(cfg.persistent_keepalive, 25);

        // Redaction check: neither Debug nor fmt_status may ever leak PrivateKey or PresharedKey!
        let mut dbg_str = StackStr::<512>::new();
        let _ = write!(dbg_str, "{cfg:?}");
        assert!(!dbg_str.as_str().contains(priv_s));
        assert!(!dbg_str.as_str().contains(psk_s));
        let mut status_str = StackStr::<256>::new();
        cfg.fmt_status(&mut status_str).unwrap();
        assert!(!status_str.as_str().contains(priv_s));
        assert!(!status_str.as_str().contains(psk_s));
        assert!(status_str.as_str().contains("endpoint=203.0.113.2:51820"));

        // Minimal config (no optional DNS, PresharedKey, PersistentKeepalive).
        let mut min_conf = StackStr::<256>::new();
        let _ = write!(
            min_conf,
            "[Interface]\nPrivateKey={priv_s}\nAddress=10.66.0.5/24\n\
             [Peer]\nPublicKey={pub_s}\nEndpoint=198.51.100.7:51820\nAllowedIPs=0.0.0.0/0\n"
        );
        let min = parse_wg_conf(min_conf.as_str()).expect("valid minimal .conf");
        assert!(!min.has_preshared_key);
        assert_eq!(min.persistent_keepalive, 0);
        assert_eq!(min.listen_port, WG_DEFAULT_PORT);
        assert!(min.allows_ip([1, 2, 3, 4]));

        // Missing fields.
        assert_eq!(
            parse_wg_conf("[Peer]\nPublicKey=a\n").unwrap_err(),
            WgConfigError::InvalidBase64
        );
        let mut s = StackStr::<256>::new();
        let _ = write!(
            s,
            "[Interface]\nAddress=10.66.0.2/32\n[Peer]\nPublicKey={pub_s}\nEndpoint=1.2.3.4:51820\nAllowedIPs=0.0.0.0/0\n"
        );
        assert_eq!(
            parse_wg_conf(s.as_str()).unwrap_err(),
            WgConfigError::MissingPrivateKey
        );

        let mut s = StackStr::<256>::new();
        let _ = write!(
            s,
            "[Interface]\nPrivateKey={priv_s}\n[Peer]\nPublicKey={pub_s}\nEndpoint=1.2.3.4:51820\nAllowedIPs=0.0.0.0/0\n"
        );
        assert_eq!(
            parse_wg_conf(s.as_str()).unwrap_err(),
            WgConfigError::MissingAddress
        );

        let mut s = StackStr::<256>::new();
        let _ = write!(
            s,
            "[Interface]\nPrivateKey={priv_s}\nAddress=10.66.0.2/32\n[Peer]\nEndpoint=1.2.3.4:51820\nAllowedIPs=0.0.0.0/0\n"
        );
        assert_eq!(
            parse_wg_conf(s.as_str()).unwrap_err(),
            WgConfigError::MissingPeerPublicKey
        );

        let mut s = StackStr::<256>::new();
        let _ = write!(
            s,
            "[Interface]\nPrivateKey={priv_s}\nAddress=10.66.0.2/32\n[Peer]\nPublicKey={pub_s}\nAllowedIPs=0.0.0.0/0\n"
        );
        assert_eq!(
            parse_wg_conf(s.as_str()).unwrap_err(),
            WgConfigError::MissingEndpoint
        );

        let mut s = StackStr::<256>::new();
        let _ = write!(
            s,
            "[Interface]\nPrivateKey={priv_s}\nAddress=10.66.0.2/32\n[Peer]\nPublicKey={pub_s}\nEndpoint=1.2.3.4:51820\n"
        );
        assert_eq!(
            parse_wg_conf(s.as_str()).unwrap_err(),
            WgConfigError::MissingAllowedIps
        );

        // Bad base64 (wrong len, non-canonical pad bits, illegal char, all-zero key).
        assert_eq!(
            decode_base64_32("not-base64"),
            Err(WgConfigError::InvalidBase64)
        );
        assert_eq!(
            decode_base64_32("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB"),
            Err(WgConfigError::InvalidBase64)
        );
        assert_eq!(
            decode_base64_32("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="),
            Err(WgConfigError::InvalidBase64)
        );
        assert_eq!(
            decode_base64_32("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA!="),
            Err(WgConfigError::InvalidBase64)
        );
        let mut s = StackStr::<256>::new();
        let _ = write!(
            s,
            "[Interface]\nPrivateKey=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAddress=10.66.0.2/32\n[Peer]\nPublicKey={pub_s}\nEndpoint=1.2.3.4:51820\nAllowedIPs=0.0.0.0/0\n"
        );
        assert_eq!(
            parse_wg_conf(s.as_str()).unwrap_err(),
            WgConfigError::InvalidKey
        );

        // Invalid CIDR & Endpoint.
        assert_eq!(
            parse_cidr_v4("10.0.0.1/33"),
            Err(WgConfigError::InvalidCidr)
        );
        assert_eq!(parse_cidr_v4("10.0.0.1"), Err(WgConfigError::InvalidCidr));
        assert_eq!(
            parse_cidr_v4("256.0.0.1/24"),
            Err(WgConfigError::InvalidCidr)
        );
        assert_eq!(
            parse_endpoint_v4("203.0.113.2:0"),
            Err(WgConfigError::InvalidPort)
        );
        assert_eq!(
            parse_endpoint_v4("203.0.113.2"),
            Err(WgConfigError::InvalidEndpoint)
        );
    }

    #[test]
    fn noise_ik_handshake_transport_replay_and_allowed_ips() {
        let mut conf_buf = [0u8; 512];
        let conf_str =
            format_local_slirp_conf([203, 0, 113, 2], 51820, &mut conf_buf).expect("format conf");
        let mut cfg = parse_wg_conf(conf_str).expect("parse local slirp conf");
        // Narrow AllowedIPs to verify enforcement on both egress & ingress!
        cfg.allowed_ips[0] = CidrV4 {
            addr: [203, 0, 113, 0],
            prefix: 24,
        };
        cfg.allowed_ips_len = 1;

        let mut init = WgPeerSession::new();
        let mut resp = WgResponder::new(
            LOCAL_PEER_SERVER_PRIV,
            x25519_public_key(&LOCAL_PEER_CLIENT_PRIV),
            LOCAL_PEER_PSK,
            CidrV4 {
                addr: LOCAL_PEER_CLIENT_ADDR,
                prefix: 32,
            },
        );

        let pkt_ok = build_ipv4_udp(
            LOCAL_PEER_CLIENT_ADDR,
            [203, 0, 113, 10],
            40000,
            51820,
            b"PING",
        );
        let pkt_ok_len = WG_IP_HLEN + WG_UDP_HLEN + 4;
        let mut wg_buf = [0u8; WG_MAX_TRANSPORT_PKT];

        // 1. Fail-closed before config load.
        assert_eq!(
            init.encrypt_ipv4(&pkt_ok[..pkt_ok_len], 1000, &mut wg_buf),
            Err(WgError::KillSwitch)
        );
        assert_eq!(init.dropped_fail_closed, 1);

        // 2. Fail-closed after config load, before handshake completes.
        init.load_config(cfg);
        assert_eq!(init.state, WgState::Configured);
        assert_eq!(
            init.encrypt_ipv4(&pkt_ok[..pkt_ok_len], 1000, &mut wg_buf),
            Err(WgError::HandshakeIncomplete)
        );
        assert_eq!(init.dropped_fail_closed, 2);

        // 3. Initiate Noise_IKpsk2 handshake (Type 1, 148B).
        let mut init_msg = [0u8; WG_HANDSHAKE_INIT_LEN];
        let i_idx = init
            .initiate_handshake(1000, 5, [0x33u8; 32], &mut init_msg)
            .expect("init handshake");
        assert_eq!(init.state, WgState::HandshakeInitiated);
        // Still fail-closed before Type 2 response!
        assert_eq!(
            init.encrypt_ipv4(&pkt_ok[..pkt_ok_len], 1000, &mut wg_buf),
            Err(WgError::HandshakeIncomplete)
        );

        // Tampered MAC1 must be rejected by responder.
        let mut bad_init = init_msg;
        bad_init[120] ^= 0x01;
        let mut resp_msg = [0u8; WG_HANDSHAKE_RESP_LEN];
        assert_eq!(
            resp.handle_handshake_init(&bad_init, [0x44u8; 32], &mut resp_msg),
            Err(WgError::BadMac1)
        );

        // Valid Type 1 -> Type 2 response.
        let (r_idx, got_i_idx) = resp
            .handle_handshake_init(&init_msg, [0x44u8; 32], &mut resp_msg)
            .expect("responder accept init");
        assert_eq!(got_i_idx, i_idx);

        // Replaying the exact same Type 1 (same TAI64N) must be rejected!
        let mut resp_msg2 = [0u8; WG_HANDSHAKE_RESP_LEN];
        assert_eq!(
            resp.handle_handshake_init(&init_msg, [0x45u8; 32], &mut resp_msg2),
            Err(WgError::Replay)
        );

        // Tampered Type 2 encrypted_nothing must be rejected by initiator.
        let mut bad_resp = resp_msg;
        bad_resp[45] ^= 0x80;
        let bad_mac1 = compute_mac1(&cfg.public_key, &bad_resp[..60]);
        bad_resp[60..76].copy_from_slice(&bad_mac1);
        assert_eq!(
            init.handle_handshake_response(&bad_resp, 1001),
            Err(WgError::AuthFailed)
        );
        assert!(!init.is_established());

        // Valid Type 2 completes handshake -> Established!
        let (li, ri) = init
            .handle_handshake_response(&resp_msg, 1001)
            .expect("initiator complete handshake");
        assert_eq!((li, ri), (i_idx, r_idx));
        assert!(init.is_established());

        // 4. AllowedIPs enforcement on egress (disallowed dst 8.8.8.8 fails closed).
        let pkt_denied = build_ipv4_udp(LOCAL_PEER_CLIENT_ADDR, [8, 8, 8, 8], 40000, 53, b"DNS?");
        assert_eq!(
            init.encrypt_ipv4(
                &pkt_denied[..WG_IP_HLEN + WG_UDP_HLEN + 4],
                1002,
                &mut wg_buf
            ),
            Err(WgError::AllowedIpsDenied)
        );
        assert_eq!(init.dropped_allowed_ips, 1);

        // 5. Bidirectional encrypted IPv4 transport round-trip.
        let tx_len = init
            .encrypt_ipv4(&pkt_ok[..pkt_ok_len], 1002, &mut wg_buf)
            .expect("encrypt allowed IPv4");
        assert_eq!(wg_buf[0], WG_MSG_TRANSPORT_DATA);
        assert_eq!(u32::from_le_bytes(wg_buf[4..8].try_into().unwrap()), r_idx);
        assert_eq!(u64::from_le_bytes(wg_buf[8..16].try_into().unwrap()), 0);

        let mut peer_rx = [0u8; WG_MAX_INNER_IPV4];
        let dec_len = resp
            .decrypt_ipv4(&wg_buf[..tx_len], &mut peer_rx)
            .expect("responder decrypt");
        assert_eq!(&peer_rx[..dec_len], &pkt_ok[..pkt_ok_len]);

        // Replaying the same packet to responder must fail!
        assert_eq!(
            resp.decrypt_ipv4(&wg_buf[..tx_len], &mut peer_rx),
            Err(WgError::Replay)
        );

        // Tampered ciphertext must fail authentication!
        let mut tampered = wg_buf;
        tampered[WG_TRANSPORT_HDR_LEN + 3] ^= 0x55;
        tampered[8..16].copy_from_slice(&1u64.to_le_bytes()); // fresh counter, bad tag
        assert_eq!(
            resp.decrypt_ipv4(&tampered[..tx_len], &mut peer_rx),
            Err(WgError::AuthFailed)
        );

        // Responder replies with allowed src 203.0.113.10 -> initiator decrypts cleanly.
        let mut reply_ipv4 = [0u8; 256];
        let rlen =
            build_inner_ipv4_udp_reply(&peer_rx[..dec_len], b"HVOS_WG_PEER_OK", &mut reply_ipv4)
                .expect("build inner ipv4 reply");
        let mut wg_reply = [0u8; WG_MAX_TRANSPORT_PKT];
        let wg_rlen = resp
            .encrypt_ipv4(&reply_ipv4[..rlen], &mut wg_reply)
            .expect("responder encrypt reply");

        let mut init_rx = [0u8; WG_MAX_INNER_IPV4];
        let got_len = init
            .decrypt_ipv4(&wg_reply[..wg_rlen], 1003, &mut init_rx)
            .expect("initiator decrypt reply");
        assert_eq!(&init_rx[..got_len], &reply_ipv4[..rlen]);
        assert_eq!(
            &init_rx[WG_IP_HLEN + WG_UDP_HLEN..got_len],
            b"HVOS_WG_PEER_OK"
        );

        // Replaying reply to initiator must be rejected.
        assert_eq!(
            init.decrypt_ipv4(&wg_reply[..wg_rlen], 1003, &mut init_rx),
            Err(WgError::Replay)
        );

        // Cryptokey routing on ingress: peer sends authenticated packet with disallowed src 192.0.2.9.
        let spoof_ipv4 = build_ipv4_udp([192, 0, 2, 9], LOCAL_PEER_CLIENT_ADDR, 53, 40000, b"BAD!");
        let wg_slen = resp
            .encrypt_ipv4(&spoof_ipv4[..WG_IP_HLEN + WG_UDP_HLEN + 4], &mut wg_reply)
            .expect("responder encrypt spoof");
        assert_eq!(
            init.decrypt_ipv4(&wg_reply[..wg_slen], 1004, &mut init_rx),
            Err(WgError::AllowedIpsDenied)
        );

        // Empty keepalive round-trip (32 bytes -> Ok(0)).
        let mut ka = [0u8; WG_KEEPALIVE_LEN];
        let ka_len = init
            .build_keepalive(1030, &mut ka)
            .expect("build keepalive");
        assert_eq!(ka_len, WG_KEEPALIVE_LEN);
        assert_eq!(resp.decrypt_ipv4(&ka, &mut peer_rx), Ok(0));

        // bring_down wipes secrets & restores fail-closed kill-switch.
        init.bring_down();
        assert_eq!(init.state, WgState::Unconfigured);
        assert_eq!(
            init.encrypt_ipv4(&pkt_ok[..pkt_ok_len], 1031, &mut wg_buf),
            Err(WgError::KillSwitch)
        );
    }

    #[test]
    fn replay_window_2048_and_timers_and_rekey() {
        // 1. 2048-bit sliding replay window boundary checks.
        let mut rw = WgReplayWindow::new();
        assert!(rw.would_accept(0));
        rw.accept(0);
        assert!(!rw.would_accept(0));

        rw.accept(2050);
        // Counter 2050 - 2047 = 3 is inside window; 2050 - 2048 = 2 is outside window.
        assert!(rw.would_accept(3));
        assert!(!rw.would_accept(2));
        assert!(!rw.would_accept(0));
        rw.accept(3);
        assert!(!rw.would_accept(3));
        // Out-of-order acceptance within window.
        assert!(rw.would_accept(1500));
        rw.accept(1500);
        assert!(!rw.would_accept(1500));
        // Reject at or above REJECT_AFTER_MESSAGES.
        assert!(!rw.would_accept(REJECT_AFTER_MESSAGES));

        // 2. Keepalive, handshake retry, rekey, and hard expiry timers.
        let mut conf_buf = [0u8; 512];
        let conf_str = format_local_slirp_conf([203, 0, 113, 2], 51820, &mut conf_buf).unwrap();
        let cfg = parse_wg_conf(conf_str).unwrap();

        let mut init = WgPeerSession::new();
        let mut resp = WgResponder::new(
            LOCAL_PEER_SERVER_PRIV,
            x25519_public_key(&LOCAL_PEER_CLIENT_PRIV),
            LOCAL_PEER_PSK,
            CidrV4 {
                addr: LOCAL_PEER_CLIENT_ADDR,
                prefix: 32,
            },
        );
        init.load_config(cfg);
        assert_eq!(init.poll_timers(100), WgTimerAction::SendHandshakeInit);

        let mut init_msg = [0u8; WG_HANDSHAKE_INIT_LEN];
        init.initiate_handshake(100, 0, [0x77u8; 32], &mut init_msg)
            .unwrap();
        assert_eq!(init.poll_timers(104), WgTimerAction::None);
        assert_eq!(init.poll_timers(105), WgTimerAction::SendHandshakeInit); // REKEY_TIMEOUT_SECS = 5

        let mut resp_msg = [0u8; WG_HANDSHAKE_RESP_LEN];
        resp.handle_handshake_init(&init_msg, [0x88u8; 32], &mut resp_msg)
            .unwrap();
        init.handle_handshake_response(&resp_msg, 101).unwrap();

        // Keepalive every 25s.
        assert_eq!(init.poll_timers(120), WgTimerAction::None);
        assert_eq!(init.poll_timers(126), WgTimerAction::SendKeepalive);
        let mut ka = [0u8; WG_KEEPALIVE_LEN];
        init.build_keepalive(126, &mut ka).unwrap();
        assert_eq!(init.poll_timers(140), WgTimerAction::None);

        // Rekey at REKEY_AFTER_TIME_SECS (101 + 120 = 221).
        assert_eq!(init.poll_timers(221), WgTimerAction::SendHandshakeInit);

        // Hard expiry at REJECT_AFTER_TIME_SECS (101 + 180 = 281) wipes session fail-closed.
        assert_eq!(init.poll_timers(281), WgTimerAction::SessionExpired);
        assert!(!init.is_established());
    }

    #[test]
    fn eth_ipv4_rewrite_round_trip() {
        let mut conf_buf = [0u8; 512];
        let conf_str = format_local_slirp_conf([203, 0, 113, 2], 51820, &mut conf_buf).unwrap();
        let cfg = parse_wg_conf(conf_str).unwrap();

        let mut init = WgPeerSession::new();
        let mut resp = WgResponder::new(
            LOCAL_PEER_SERVER_PRIV,
            x25519_public_key(&LOCAL_PEER_CLIENT_PRIV),
            LOCAL_PEER_PSK,
            CidrV4 {
                addr: LOCAL_PEER_CLIENT_ADDR,
                prefix: 32,
            },
        );
        init.load_config(cfg);
        let mut init_msg = [0u8; WG_HANDSHAKE_INIT_LEN];
        let mut resp_msg = [0u8; WG_HANDSHAKE_RESP_LEN];
        init.initiate_handshake(500, 0, [0x12u8; 32], &mut init_msg)
            .unwrap();
        resp.handle_handshake_init(&init_msg, [0x34u8; 32], &mut resp_msg)
            .unwrap();
        init.handle_handshake_response(&resp_msg, 500).unwrap();

        // Build Ethernet frame from uplink_ip 203.0.113.15 -> 203.0.113.10.
        let uplink_ip = [203, 0, 113, 15];
        let inner_ip = build_ipv4_udp(uplink_ip, [203, 0, 113, 10], 55555, 51820, b"HELLO_WG");
        let ip_len = WG_IP_HLEN + WG_UDP_HLEN + 8;
        let mut eth_in = [0u8; 256];
        eth_in[0..6].copy_from_slice(&[0x52, 0x55, 0xcb, 0x00, 0x71, 0x02]);
        eth_in[6..12].copy_from_slice(&[0x52, 0x54, 0x00, 0x12, 0x34, 0x01]);
        eth_in[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
        eth_in[WG_ETH_HLEN..WG_ETH_HLEN + ip_len].copy_from_slice(&inner_ip[..ip_len]);

        let mut wg_tx = [0u8; WG_MAX_TRANSPORT_PKT];
        let wg_len = init
            .encap_eth_ipv4(&eth_in[..WG_ETH_HLEN + ip_len], uplink_ip, 501, &mut wg_tx)
            .expect("encap eth ipv4");

        // Responder sees inner src_ip rewritten to tunnel Interface Address 10.66.0.2!
        let mut peer_rx = [0u8; WG_MAX_INNER_IPV4];
        let prx_len = resp.decrypt_ipv4(&wg_tx[..wg_len], &mut peer_rx).unwrap();
        assert_eq!(&peer_rx[12..16], &LOCAL_PEER_CLIENT_ADDR);
        assert_eq!(&peer_rx[16..20], &[203, 0, 113, 10]);
        // Verify IPv4 header checksum is valid (ones_checksum == 0).
        assert_eq!(ones_checksum(&peer_rx[..WG_IP_HLEN], 0), 0);

        // Responder replies -> initiator decaps & rewrites dst_ip back to uplink_ip 203.0.113.15.
        let mut reply_ip = [0u8; 256];
        let rlen =
            build_inner_ipv4_udp_reply(&peer_rx[..prx_len], b"OK_BACK", &mut reply_ip).unwrap();
        let mut wg_rx = [0u8; WG_MAX_TRANSPORT_PKT];
        let wg_rlen = resp.encrypt_ipv4(&reply_ip[..rlen], &mut wg_rx).unwrap();

        let mut eth_out = [0u8; 256];
        let out_len = init
            .decap_eth_ipv4(
                &wg_rx[..wg_rlen],
                [0x52, 0x54, 0x00, 0x12, 0x34, 0x01],
                [0x52, 0x55, 0xcb, 0x00, 0x71, 0x02],
                uplink_ip,
                502,
                &mut eth_out,
            )
            .expect("decap eth ipv4");
        assert_eq!(&eth_out[WG_ETH_HLEN + 16..WG_ETH_HLEN + 20], &uplink_ip);
        assert_eq!(
            ones_checksum(&eth_out[WG_ETH_HLEN..WG_ETH_HLEN + WG_IP_HLEN], 0),
            0
        );
        assert_eq!(
            &eth_out[WG_ETH_HLEN + WG_IP_HLEN + WG_UDP_HLEN..out_len],
            b"OK_BACK"
        );
    }

    #[test]
    fn noise_ik_no_psk_mismatch_and_forged_counter_safety() {
        // 1. Handshake succeeds without PSK when both sides omit PSK.
        let client_priv = [0x21u8; 32];
        let server_priv = [0x32u8; 32];
        let client_pub = x25519_public_key(&client_priv);
        let server_pub = x25519_public_key(&server_priv);
        let c_b64 = encode_base64_32(&client_priv);
        let s_b64 = encode_base64_32(&server_pub);
        let mut conf = StackStr::<256>::new();
        let _ = write!(
            conf,
            "[Interface]\nPrivateKey={}\nAddress=10.77.0.2/32\n\
             [Peer]\nPublicKey={}\nEndpoint=198.51.100.1:51820\nAllowedIPs=0.0.0.0/0\n",
            core::str::from_utf8(&c_b64).unwrap(),
            core::str::from_utf8(&s_b64).unwrap(),
        );
        let cfg = parse_wg_conf(conf.as_str()).unwrap();
        assert!(!cfg.has_preshared_key);

        let mut init = WgPeerSession::new();
        init.load_config(cfg);
        let mut resp = WgResponder::new(
            server_priv,
            client_pub,
            [0u8; 32],
            CidrV4 {
                addr: [10, 77, 0, 2],
                prefix: 32,
            },
        );
        let mut init_msg = [0u8; WG_HANDSHAKE_INIT_LEN];
        let mut resp_msg = [0u8; WG_HANDSHAKE_RESP_LEN];
        let (li, ri);
        init.initiate_handshake(2000, 0, [0x55u8; 32], &mut init_msg)
            .unwrap();
        let (r_idx, _) = resp
            .handle_handshake_init(&init_msg, [0x66u8; 32], &mut resp_msg)
            .unwrap();
        (li, ri) = init.handle_handshake_response(&resp_msg, 2000).unwrap();
        assert_eq!(ri, r_idx);
        assert!(init.is_established());

        // 2. Forged packet with huge counter (10_000) fails AEAD and MUST NOT advance replay window.
        let mut forged = [0u8; WG_KEEPALIVE_LEN];
        forged[0..4].copy_from_slice(&[WG_MSG_TRANSPORT_DATA, 0, 0, 0]);
        forged[4..8].copy_from_slice(&li.to_le_bytes());
        forged[8..16].copy_from_slice(&10_000u64.to_le_bytes());
        let mut out = [0u8; WG_MAX_INNER_IPV4];
        assert_eq!(
            init.decrypt_ipv4(&forged, 2001, &mut out),
            Err(WgError::AuthFailed)
        );
        // Legitimate packet with counter 0 from responder is still accepted!
        let p = build_ipv4_udp([1, 1, 1, 1], [10, 77, 0, 2], 53, 50000, b"OK");
        let mut wg_pkt = [0u8; WG_MAX_TRANSPORT_PKT];
        let n = resp
            .encrypt_ipv4(&p[..WG_IP_HLEN + WG_UDP_HLEN + 2], &mut wg_pkt)
            .unwrap();
        assert_eq!(
            init.decrypt_ipv4(&wg_pkt[..n], 2001, &mut out),
            Ok(WG_IP_HLEN + WG_UDP_HLEN + 2)
        );

        // 3. PSK mismatch between initiator and responder fails Type 2 authentication.
        let mut init_bad_psk = WgPeerSession::new();
        let mut cfg_psk = cfg;
        cfg_psk.preshared_key = [0x99u8; 32];
        cfg_psk.has_preshared_key = true;
        init_bad_psk.load_config(cfg_psk);
        init_bad_psk
            .initiate_handshake(2002, 0, [0x71u8; 32], &mut init_msg)
            .unwrap();
        resp.handle_handshake_init(&init_msg, [0x72u8; 32], &mut resp_msg)
            .unwrap();
        assert_eq!(
            init_bad_psk.handle_handshake_response(&resp_msg, 2002),
            Err(WgError::AuthFailed)
        );
        assert!(!init_bad_psk.is_established());

        // 4. Unknown initiator static key is rejected by responder.
        let mut wrong_resp = WgResponder::new(
            server_priv,
            [0x44u8; 32], // does not match client_pub
            [0u8; 32],
            CidrV4::ZERO,
        );
        init.initiate_handshake(2005, 0, [0x73u8; 32], &mut init_msg)
            .unwrap();
        assert_eq!(
            wrong_resp.handle_handshake_init(&init_msg, [0x74u8; 32], &mut resp_msg),
            Err(WgError::AuthFailed)
        );
    }
}
