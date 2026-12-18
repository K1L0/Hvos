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
    // Final partial block (RFC 8439 §2.5.1: only when rem > 0).
    if rem > 0 {
        let mut block = [0u8; 16];
        block[..rem].copy_from_slice(&data[idx..]);
        step(&mut h, &block, rem);
    }

    // Constant-time final reduction mod (2^130 - 5).
    let mut g = [0u32; 5];
    let mut gc = h[0] + 5;
    g[0] = gc & 0x3ff_ffff;
    gc >>= 26;
    gc += h[1];
    g[1] = gc & 0x3ff_ffff;
    gc >>= 26;
    gc += h[2];
    g[2] = gc & 0x3ff_ffff;
    gc >>= 26;
    gc += h[3];
    g[3] = gc & 0x3ff_ffff;
    gc >>= 26;
    let g4 = h[4].wrapping_add(gc).wrapping_sub(1 << 26);
    let mask = (g4 >> 31).wrapping_sub(1);
    g[4] = g4 & 0x3ff_ffff;
    for k in 0..5 {
        h[k] = (h[k] & !mask) | (g[k] & mask);
    }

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

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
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

// ---------------------------------------------------------------------------
// WireGuard UDP peer datagram framing, replay protection & kill-switch (card 45.3)
// ---------------------------------------------------------------------------

/// Default WireGuard UDP port (`51820`).
pub const WG_DEFAULT_PORT: u16 = 51820;
/// Ethernet header length (bytes).
pub const WG_ETH_HLEN: usize = 14;
/// IPv4 header length without options (bytes).
pub const WG_IP_HLEN: usize = 20;
/// UDP header length (bytes).
pub const WG_UDP_HLEN: usize = 8;
/// Outer Ethernet + IPv4 + UDP header overhead (42 bytes).
pub const WG_OUTER_HLEN: usize = WG_ETH_HLEN + WG_IP_HLEN + WG_UDP_HLEN;
/// Maximum inner frame size that still fits inside a standard 1514-byte outer Ethernet frame
/// once wrapped in IPv4 + UDP + WireGuard header + Poly1305 tag (`1514 - 42 - 28 = 1444`).
pub const WG_MAX_INNER_FOR_UDP: usize = 1444;

/// Configured WireGuard UDP peer endpoint for real `sys-net` / SLIRP egress (card 45.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VpnPeerEndpoint {
    pub local_mac: [u8; 6],
    pub peer_mac: [u8; 6],
    pub local_ip: [u8; 4],
    pub peer_ip: [u8; 4],
    pub local_port: u16,
    pub peer_port: u16,
    pub key: Key,
}

/// Reason a tunnel encap/decap operation dropped a packet (fail-closed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VpnDropReason {
    /// Tunnel is down (`vpn-down`) or no peer endpoint is configured.
    KillSwitch,
    /// Frame exceeds the UDP tunnel MTU or output buffer capacity.
    Oversized,
    /// Inbound Ethernet frame is not a UDP datagram from the configured peer endpoint.
    NotTunnelPacket,
    /// WireGuard header or ChaCha20-Poly1305 AEAD tag verification failed.
    AuthFailed,
    /// Packet counter is a duplicate or falls behind the 64-packet anti-replay window.
    Replay,
}

/// 64-packet sliding-window anti-replay filter (RFC 6479 / WireGuard convention).
///
/// Callers MUST check [`ReplayWindow::would_accept`] before authenticating and call
/// [`ReplayWindow::accept`] *only* after Poly1305 verification succeeds so forged packets cannot
/// advance the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayWindow {
    seen_any: bool,
    highest: u64,
    bitmap: u64,
}

impl Default for ReplayWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayWindow {
    pub const fn new() -> Self {
        Self {
            seen_any: false,
            highest: 0,
            bitmap: 0,
        }
    }

    pub const fn reset(&mut self) {
        self.seen_any = false;
        self.highest = 0;
        self.bitmap = 0;
    }

    /// Returns `true` if `counter` has not yet been seen and lies within the active window.
    pub const fn would_accept(&self, counter: u64) -> bool {
        if !self.seen_any {
            return true;
        }
        if counter > self.highest {
            return true;
        }
        let diff = self.highest - counter;
        if diff >= 64 {
            return false;
        }
        (self.bitmap & (1u64 << diff)) == 0
    }

    /// Commits an authenticated `counter` into the sliding window.
    pub fn accept(&mut self, counter: u64) {
        if !self.seen_any {
            self.seen_any = true;
            self.highest = counter;
            self.bitmap = 1;
            return;
        }
        if counter > self.highest {
            let diff = counter - self.highest;
            if diff >= 64 {
                self.bitmap = 1;
            } else {
                self.bitmap = (self.bitmap << diff) | 1;
            }
            self.highest = counter;
        } else {
            let diff = self.highest - counter;
            if diff < 64 {
                self.bitmap |= 1u64 << diff;
            }
        }
    }
}

/// Pure, heap-free WireGuard UDP peer tunnel state machine (card 45.3).
///
/// Defaults to down/unconfigured (`up == false`, `peer == None`), so every outbound frame fails
/// closed (`VpnDropReason::KillSwitch`) until [`VpnTunnelState::bring_up`] installs a peer.
#[derive(Clone, Copy, Debug)]
pub struct VpnTunnelState {
    pub up: bool,
    pub peer: Option<VpnPeerEndpoint>,
    pub tx_counter: u64,
    pub rx_replay: ReplayWindow,
    pub tx_encap: u64,
    pub rx_decap: u64,
    pub dropped_killswitch: u64,
    pub dropped_auth: u64,
    pub dropped_replay: u64,
}

impl Default for VpnTunnelState {
    fn default() -> Self {
        Self::new()
    }
}

impl VpnTunnelState {
    pub const fn new() -> Self {
        Self {
            up: false,
            peer: None,
            tx_counter: 1,
            rx_replay: ReplayWindow::new(),
            tx_encap: 0,
            rx_decap: 0,
            dropped_killswitch: 0,
            dropped_auth: 0,
            dropped_replay: 0,
        }
    }

    /// True only when `vpn-up` is active *and* a valid peer endpoint (`peer_port != 0`) is set.
    pub const fn is_active(&self) -> bool {
        match self.peer {
            Some(p) => self.up && p.peer_port != 0 && p.local_port != 0,
            None => false,
        }
    }

    /// Bring the tunnel up against `peer`. Resets the inbound replay window for the new session.
    pub fn bring_up(&mut self, peer: VpnPeerEndpoint) {
        self.peer = Some(peer);
        self.up = true;
        self.rx_replay.reset();
    }

    /// Tear the tunnel down and clear peer key material (fail-closed kill-switch engaged).
    pub fn bring_down(&mut self) {
        self.up = false;
        self.peer = None;
        self.rx_replay.reset();
    }

    /// Encapsulates `inner_frame` into a WireGuard `WG_TYPE_DATA` ChaCha20-Poly1305 packet
    /// (`wg_out`). Fails closed with [`VpnDropReason::KillSwitch`] when the tunnel is down or
    /// unconfigured.
    pub fn encap_wg_payload(
        &mut self,
        inner_frame: &[u8],
        wg_out: &mut [u8],
    ) -> Result<usize, VpnDropReason> {
        let Some(peer) = self.peer.filter(|_| self.is_active()) else {
            self.dropped_killswitch += 1;
            return Err(VpnDropReason::KillSwitch);
        };
        if inner_frame.len() > WG_MAX_INNER_FOR_UDP {
            return Err(VpnDropReason::Oversized);
        }
        let need = TUNNEL_HEADER_LEN + inner_frame.len() + TUNNEL_TAG_LEN;
        if wg_out.len() < need {
            return Err(VpnDropReason::Oversized);
        }
        let ctr = self.tx_counter;
        self.tx_counter = self.tx_counter.wrapping_add(1);
        let n = tunnel_encap(&peer.key, ctr, inner_frame, &mut wg_out[..need]);
        self.tx_encap += 1;
        Ok(n)
    }

    /// Encapsulates `inner_frame` and wraps the ChaCha20-Poly1305 payload in an outer
    /// Ethernet + IPv4 + UDP frame addressed to the configured peer endpoint.
    pub fn encap_udp_frame(
        &mut self,
        inner_frame: &[u8],
        outer_eth_out: &mut [u8],
    ) -> Result<usize, VpnDropReason> {
        let Some(peer) = self.peer.filter(|_| self.is_active()) else {
            self.dropped_killswitch += 1;
            return Err(VpnDropReason::KillSwitch);
        };
        let mut wg_buf = [0u8; TUNNEL_MAX];
        let wg_len = self.encap_wg_payload(inner_frame, &mut wg_buf)?;
        wrap_wg_udp_frame(&peer, &wg_buf[..wg_len], outer_eth_out).ok_or(VpnDropReason::Oversized)
    }

    /// Verifies anti-replay and ChaCha20-Poly1305 AEAD on a raw WireGuard payload `wg_pkt`,
    /// writing the recovered inner Ethernet frame to `inner_out`.
    pub fn decap_wg_payload(
        &mut self,
        wg_pkt: &[u8],
        inner_out: &mut [u8],
    ) -> Result<usize, VpnDropReason> {
        let Some(peer) = self.peer.filter(|_| self.is_active()) else {
            self.dropped_killswitch += 1;
            return Err(VpnDropReason::KillSwitch);
        };
        if wg_pkt.len() < TUNNEL_HEADER_LEN + TUNNEL_TAG_LEN {
            self.dropped_auth += 1;
            return Err(VpnDropReason::AuthFailed);
        }
        if u32::from_le_bytes(wg_pkt[0..4].try_into().unwrap()) != WG_TYPE_DATA {
            self.dropped_auth += 1;
            return Err(VpnDropReason::AuthFailed);
        }
        let counter = u64::from_le_bytes(wg_pkt[4..12].try_into().unwrap());
        if !self.rx_replay.would_accept(counter) {
            self.dropped_replay += 1;
            return Err(VpnDropReason::Replay);
        }
        let Some(inner_len) = tunnel_decap(&peer.key, wg_pkt, inner_out) else {
            self.dropped_auth += 1;
            return Err(VpnDropReason::AuthFailed);
        };
        self.rx_replay.accept(counter);
        self.rx_decap += 1;
        Ok(inner_len)
    }

    /// Parses an inbound outer Ethernet + IPv4 + UDP frame from the configured peer endpoint,
    /// verifies anti-replay + Poly1305 AEAD, and writes the inner frame to `inner_out`.
    pub fn decap_udp_frame(
        &mut self,
        outer_eth: &[u8],
        inner_out: &mut [u8],
    ) -> Result<usize, VpnDropReason> {
        let Some(peer) = self.peer.filter(|_| self.is_active()) else {
            return Err(VpnDropReason::KillSwitch);
        };
        let Some(wg_pkt) = unwrap_wg_udp_frame(&peer, outer_eth) else {
            return Err(VpnDropReason::NotTunnelPacket);
        };
        self.decap_wg_payload(wg_pkt, inner_out)
    }
}

/// One's-complement checksum (RFC 1071) over `data` with an initial accumulator `init`.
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

/// Computes the RFC 768 UDP checksum over IPv4 pseudo-header + UDP header + payload.
fn udp_ipv4_checksum(src_ip: [u8; 4], dst_ip: [u8; 4], udp_segment: &[u8]) -> u16 {
    let mut pseudo = [0u8; 12];
    pseudo[0..4].copy_from_slice(&src_ip);
    pseudo[4..8].copy_from_slice(&dst_ip);
    pseudo[9] = 17; // IPPROTO_UDP
    pseudo[10..12].copy_from_slice(&(udp_segment.len() as u16).to_be_bytes());
    let mut sum = 0u32;
    for c in pseudo.chunks_exact(2) {
        sum += u32::from(u16::from_be_bytes([c[0], c[1]]));
    }
    let c = ones_checksum(udp_segment, sum);
    if c == 0 { 0xFFFF } else { c }
}

/// Wraps a sealed WireGuard `wg_payload` in an outer Ethernet + IPv4 + UDP frame addressed from
/// `peer.local_ip:peer.local_port` to `peer.peer_ip:peer.peer_port`.
pub fn wrap_wg_udp_frame(
    peer: &VpnPeerEndpoint,
    wg_payload: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let udp_len = WG_UDP_HLEN + wg_payload.len();
    let ip_len = WG_IP_HLEN + udp_len;
    let total = WG_ETH_HLEN + ip_len;
    if total > out.len() || ip_len > u16::MAX as usize {
        return None;
    }
    // Ethernet header
    out[0..6].copy_from_slice(&peer.peer_mac);
    out[6..12].copy_from_slice(&peer.local_mac);
    out[12..14].copy_from_slice(&0x0800u16.to_be_bytes());

    // IPv4 header
    let ip = &mut out[WG_ETH_HLEN..WG_ETH_HLEN + WG_IP_HLEN];
    ip.fill(0);
    ip[0] = 0x45;
    ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
    ip[6] = 0x40; // DF
    ip[8] = 64; // TTL
    ip[9] = 17; // UDP
    ip[12..16].copy_from_slice(&peer.local_ip);
    ip[16..20].copy_from_slice(&peer.peer_ip);
    let ip_csum = ones_checksum(ip, 0);
    ip[10..12].copy_from_slice(&ip_csum.to_be_bytes());

    // UDP header + payload
    let udp_start = WG_ETH_HLEN + WG_IP_HLEN;
    let udp = &mut out[udp_start..total];
    udp[0..2].copy_from_slice(&peer.local_port.to_be_bytes());
    udp[2..4].copy_from_slice(&peer.peer_port.to_be_bytes());
    udp[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    udp[6..8].fill(0);
    udp[WG_UDP_HLEN..].copy_from_slice(wg_payload);
    let u_csum = udp_ipv4_checksum(peer.local_ip, peer.peer_ip, udp);
    udp[6..8].copy_from_slice(&u_csum.to_be_bytes());

    Some(total)
}

/// If `outer_eth` is an IPv4/UDP datagram from `peer.peer_ip:peer.peer_port` addressed to
/// `peer.local_port`, returns the UDP payload slice (the raw WireGuard packet).
pub fn unwrap_wg_udp_frame<'a>(peer: &VpnPeerEndpoint, outer_eth: &'a [u8]) -> Option<&'a [u8]> {
    if outer_eth.len() < WG_OUTER_HLEN {
        return None;
    }
    if u16::from_be_bytes([outer_eth[12], outer_eth[13]]) != 0x0800 {
        return None;
    }
    let ip = &outer_eth[WG_ETH_HLEN..];
    if ip[0] >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(ip[0] & 0x0F) * 4;
    let ip_total = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    if ihl < WG_IP_HLEN || ip_total < ihl + WG_UDP_HLEN || ip_total > ip.len() {
        return None;
    }
    if ip[9] != 17 {
        return None;
    }
    let src_ip = [ip[12], ip[13], ip[14], ip[15]];
    if src_ip != peer.peer_ip {
        return None;
    }
    let udp = &ip[ihl..ip_total];
    let sport = u16::from_be_bytes([udp[0], udp[1]]);
    let dport = u16::from_be_bytes([udp[2], udp[3]]);
    let ulen = usize::from(u16::from_be_bytes([udp[4], udp[5]]));
    if sport != peer.peer_port || dport != peer.local_port || ulen < WG_UDP_HLEN || ulen > udp.len()
    {
        return None;
    }
    Some(&udp[WG_UDP_HLEN..ulen])
}

/// Builds a valid inner Ethernet + IPv4 + UDP reply frame in `out_eth` by swapping MACs, IPv4
/// addresses, and UDP ports from `req_inner_eth` and writing `reply_payload` with fresh IPv4 and
/// UDP checksums. Used by the host-side WireGuard UDP peer terminator (`UdpTunnelTerminator`).
pub fn build_inner_udp_reply(
    req_inner_eth: &[u8],
    reply_payload: &[u8],
    out_eth: &mut [u8],
) -> Option<usize> {
    if req_inner_eth.len() < WG_OUTER_HLEN {
        return None;
    }
    if u16::from_be_bytes([req_inner_eth[12], req_inner_eth[13]]) != 0x0800 {
        return None;
    }
    let rip = &req_inner_eth[WG_ETH_HLEN..];
    if rip[0] >> 4 != 4 || rip[9] != 17 {
        return None;
    }
    let rihl = usize::from(rip[0] & 0x0F) * 4;
    if rihl < WG_IP_HLEN || rip.len() < rihl + WG_UDP_HLEN {
        return None;
    }
    let rudp = &rip[rihl..];
    let req_sport = u16::from_be_bytes([rudp[0], rudp[1]]);
    let req_dport = u16::from_be_bytes([rudp[2], rudp[3]]);
    let req_src_ip = [rip[12], rip[13], rip[14], rip[15]];
    let req_dst_ip = [rip[16], rip[17], rip[18], rip[19]];

    let udp_len = WG_UDP_HLEN + reply_payload.len();
    let ip_len = WG_IP_HLEN + udp_len;
    let total = WG_ETH_HLEN + ip_len;
    if total > out_eth.len() || ip_len > u16::MAX as usize {
        return None;
    }
    // Swap Ethernet dst <-> src.
    out_eth[0..6].copy_from_slice(&req_inner_eth[6..12]);
    out_eth[6..12].copy_from_slice(&req_inner_eth[0..6]);
    out_eth[12..14].copy_from_slice(&0x0800u16.to_be_bytes());

    // IPv4 header with swapped src <-> dst.
    let ip = &mut out_eth[WG_ETH_HLEN..WG_ETH_HLEN + WG_IP_HLEN];
    ip.fill(0);
    ip[0] = 0x45;
    ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
    ip[8] = 64;
    ip[9] = 17;
    ip[12..16].copy_from_slice(&req_dst_ip);
    ip[16..20].copy_from_slice(&req_src_ip);
    let ip_csum = ones_checksum(ip, 0);
    ip[10..12].copy_from_slice(&ip_csum.to_be_bytes());

    // UDP header with swapped sport <-> dport + reply payload.
    let udp_start = WG_ETH_HLEN + WG_IP_HLEN;
    let udp = &mut out_eth[udp_start..total];
    udp[0..2].copy_from_slice(&req_dport.to_be_bytes());
    udp[2..4].copy_from_slice(&req_sport.to_be_bytes());
    udp[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    udp[6..8].fill(0);
    udp[WG_UDP_HLEN..].copy_from_slice(reply_payload);
    let u_csum = udp_ipv4_checksum(req_dst_ip, req_src_ip, udp);
    udp[6..8].copy_from_slice(&u_csum.to_be_bytes());

    Some(total)
}

/// Parses a BOOTP `bp_file` tag of the form `b"wg:<port>\0..."` into the host UDP peer port.
pub fn parse_wg_bootfile_port(bp_file: &[u8]) -> Option<u16> {
    if bp_file.len() < 4 || &bp_file[..3] != b"wg:" {
        return None;
    }
    let mut port: u32 = 0;
    let mut digits = 0usize;
    for &b in &bp_file[3..] {
        if b == 0 || b == b' ' || b == b'\n' || b == b'\r' {
            break;
        }
        if !b.is_ascii_digit() {
            return None;
        }
        port = port * 10 + u32::from(b - b'0');
        if port > u32::from(u16::MAX) {
            return None;
        }
        digits += 1;
    }
    if digits == 0 || port == 0 {
        return None;
    }
    Some(port as u16)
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
        // RFC 8439 §2.8.2 expected 16-byte authentication tag.
        assert_eq!(
            &sealed[AEAD_PLAINTEXT.len()..AEAD_PLAINTEXT.len() + 16],
            &[
                0x1a, 0xe1, 0x0b, 0x59, 0x4f, 0x09, 0xe2, 0x6a, 0x7e, 0x90, 0x2e, 0xcb, 0xd0, 0x60,
                0x06, 0x91
            ]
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
        // RFC 8439 §2.8.2 expected 16-byte authentication tag.
        assert_eq!(
            &sealed[AEAD_PLAINTEXT.len()..AEAD_PLAINTEXT.len() + 16],
            &[
                0x1a, 0xe1, 0x0b, 0x59, 0x4f, 0x09, 0xe2, 0x6a, 0x7e, 0x90, 0x2e, 0xcb, 0xd0, 0x60,
                0x06, 0x91
            ]
        );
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

    fn test_peer() -> VpnPeerEndpoint {
        VpnPeerEndpoint {
            local_mac: [0x52, 0x54, 0x00, 0x12, 0x34, 0x02],
            peer_mac: [0x52, 0x55, 0xcb, 0x00, 0x71, 0x02],
            local_ip: [203, 0, 113, 15],
            peer_ip: [203, 0, 113, 2],
            local_port: WG_DEFAULT_PORT,
            peer_port: 51821,
            key: TUNNEL_KEY,
        }
    }

    fn sample_inner_udp_eth(payload: &[u8]) -> [u8; 128] {
        let mut eth = [0u8; 128];
        let ep = VpnPeerEndpoint {
            local_mac: [0x52, 0x54, 0x00, 0x12, 0x34, 0x02],
            peer_mac: [0x52, 0x55, 0xcb, 0x00, 0x71, 0x02],
            local_ip: [203, 0, 113, 15],
            peer_ip: [203, 0, 113, 10],
            local_port: 44000,
            peer_port: WG_DEFAULT_PORT,
            key: TUNNEL_KEY,
        };
        let _ = wrap_wg_udp_frame(&ep, payload, &mut eth).unwrap();
        eth
    }

    #[test]
    fn udp_peer_encap_decap_round_trip() {
        let client_peer = test_peer();
        let server_peer = VpnPeerEndpoint {
            local_mac: client_peer.peer_mac,
            peer_mac: client_peer.local_mac,
            local_ip: client_peer.peer_ip,
            peer_ip: client_peer.local_ip,
            local_port: client_peer.peer_port,
            peer_port: client_peer.local_port,
            key: TUNNEL_KEY,
        };

        let mut client = VpnTunnelState::new();
        let mut server = VpnTunnelState::new();
        client.bring_up(client_peer);
        server.bring_up(server_peer);

        let payload = b"HVOS_WG_PING_PAYLOAD";
        let inner_buf = sample_inner_udp_eth(payload);
        let inner_len = WG_OUTER_HLEN + payload.len();
        let inner = &inner_buf[..inner_len];

        let mut outer = [0u8; 1514];
        let outer_len = client.encap_udp_frame(inner, &mut outer).unwrap();
        assert_eq!(
            outer_len,
            WG_OUTER_HLEN + TUNNEL_HEADER_LEN + inner_len + TUNNEL_TAG_LEN
        );
        // Verify outer IPv4 header checksum validates to 0.
        assert_eq!(
            ones_checksum(&outer[WG_ETH_HLEN..WG_ETH_HLEN + WG_IP_HLEN], 0),
            0
        );
        // Ciphertext must not leak plaintext payload.
        assert!(
            !outer[..outer_len]
                .windows(payload.len())
                .any(|w| w == payload)
        );

        let mut recovered = [0u8; 1514];
        let rec_len = server
            .decap_udp_frame(&outer[..outer_len], &mut recovered)
            .unwrap();
        assert_eq!(rec_len, inner_len);
        assert_eq!(&recovered[..rec_len], inner);
        assert_eq!(client.tx_encap, 1);
        assert_eq!(server.rx_decap, 1);
    }

    #[test]
    fn udp_peer_rejects_replay_and_tamper() {
        let client_peer = test_peer();
        let server_peer = VpnPeerEndpoint {
            local_mac: client_peer.peer_mac,
            peer_mac: client_peer.local_mac,
            local_ip: client_peer.peer_ip,
            peer_ip: client_peer.local_ip,
            local_port: client_peer.peer_port,
            peer_port: client_peer.local_port,
            key: TUNNEL_KEY,
        };

        let mut client = VpnTunnelState::new();
        let mut server = VpnTunnelState::new();
        client.bring_up(client_peer);
        server.bring_up(server_peer);

        let inner = &sample_inner_udp_eth(b"packet-1")[..WG_OUTER_HLEN + 8];
        let mut outer1 = [0u8; 1514];
        let len1 = client.encap_udp_frame(inner, &mut outer1).unwrap();
        let mut out = [0u8; 1514];

        // Tampered packet with huge counter must fail auth AND NOT advance replay window.
        let mut forged = outer1;
        forged[WG_OUTER_HLEN + 4..WG_OUTER_HLEN + 12].copy_from_slice(&9999u64.to_le_bytes());
        assert_eq!(
            server.decap_udp_frame(&forged[..len1], &mut out),
            Err(VpnDropReason::AuthFailed)
        );
        assert_eq!(server.dropped_auth, 1);

        // Tampered ciphertext byte must fail auth.
        let mut flipped = outer1;
        flipped[WG_OUTER_HLEN + TUNNEL_HEADER_LEN + 3] ^= 0x80;
        assert_eq!(
            server.decap_udp_frame(&flipped[..len1], &mut out),
            Err(VpnDropReason::AuthFailed)
        );
        assert_eq!(server.dropped_auth, 2);

        // Original counter=1 still accepted (forged counter did not poison replay window).
        assert_eq!(
            server.decap_udp_frame(&outer1[..len1], &mut out),
            Ok(inner.len())
        );
        // Immediate replay of counter=1 must be rejected.
        assert_eq!(
            server.decap_udp_frame(&outer1[..len1], &mut out),
            Err(VpnDropReason::Replay)
        );
        assert_eq!(server.dropped_replay, 1);

        // Advance beyond the 64-packet window and verify stale counters are rejected.
        client.tx_counter = 2;
        let mut outer2 = [0u8; 1514];
        let len2 = client.encap_udp_frame(inner, &mut outer2).unwrap();
        client.tx_counter = 100;
        let mut outer100 = [0u8; 1514];
        let len100 = client.encap_udp_frame(inner, &mut outer100).unwrap();
        assert_eq!(
            server.decap_udp_frame(&outer100[..len100], &mut out),
            Ok(inner.len())
        );
        assert_eq!(
            server.decap_udp_frame(&outer2[..len2], &mut out),
            Err(VpnDropReason::Replay)
        );
        assert_eq!(server.dropped_replay, 2);
    }

    #[test]
    fn kill_switch_drops_when_down_or_unconfigured() {
        let mut st = VpnTunnelState::new();
        let inner = &sample_inner_udp_eth(b"secret")[..WG_OUTER_HLEN + 6];
        let mut out = [0u8; 1514];

        // Default state is down/unconfigured -> fail closed.
        assert!(!st.is_active());
        assert_eq!(
            st.encap_udp_frame(inner, &mut out),
            Err(VpnDropReason::KillSwitch)
        );
        assert_eq!(st.dropped_killswitch, 1);

        // Unconfigured peer (port == 0) must also fail closed even after bring_up.
        let mut bad_peer = test_peer();
        bad_peer.peer_port = 0;
        st.bring_up(bad_peer);
        assert!(!st.is_active());
        assert_eq!(
            st.encap_udp_frame(inner, &mut out),
            Err(VpnDropReason::KillSwitch)
        );
        assert_eq!(st.dropped_killswitch, 2);

        // Valid peer -> succeeds, then bring_down -> fails closed again.
        st.bring_up(test_peer());
        assert!(st.is_active());
        assert!(st.encap_udp_frame(inner, &mut out).is_ok());
        st.bring_down();
        assert!(!st.is_active());
        assert_eq!(
            st.encap_udp_frame(inner, &mut out),
            Err(VpnDropReason::KillSwitch)
        );
        assert_eq!(st.dropped_killswitch, 3);
    }

    #[test]
    fn inner_udp_reply_and_bootfile_parser() {
        let req = sample_inner_udp_eth(b"ping");
        let mut rep = [0u8; 256];
        let rep_len =
            build_inner_udp_reply(&req[..WG_OUTER_HLEN + 4], b"HVOS_WG_PEER_OK", &mut rep).unwrap();
        assert_eq!(rep_len, WG_OUTER_HLEN + 15);
        // MACs, IPs, ports swapped and IPv4 checksum valid.
        assert_eq!(&rep[0..6], &req[6..12]);
        assert_eq!(&rep[6..12], &req[0..6]);
        assert_eq!(&rep[26..30], &req[30..34]);
        assert_eq!(&rep[30..34], &req[26..30]);
        assert_eq!(
            ones_checksum(&rep[WG_ETH_HLEN..WG_ETH_HLEN + WG_IP_HLEN], 0),
            0
        );
        assert_eq!(&rep[WG_OUTER_HLEN..rep_len], b"HVOS_WG_PEER_OK");

        assert_eq!(parse_wg_bootfile_port(b"wg:51820\0\0"), Some(51820));
        assert_eq!(parse_wg_bootfile_port(b"wg:43210"), Some(43210));
        assert_eq!(parse_wg_bootfile_port(b"wg:0\0"), None);
        assert_eq!(parse_wg_bootfile_port(b"wg:99999\0"), None);
        assert_eq!(parse_wg_bootfile_port(b"pxelinux.0\0"), None);
    }
}
