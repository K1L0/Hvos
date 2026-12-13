//! Built-in `hvpkg` catalog fixtures (card 39.1).
//!
//! `dom0` has no TCP/HTTP client stack, so the `hvpkg` CLI operates on a deterministic in-ROM
//! catalog mirroring the `/pkg/*` bundles the xtask `HttpResponder` serves (see
//! `xtask/src/qemu.rs`). Every bundle is an `HVPKG01` manifest (`hv_abi::PkgHeader`) followed by
//! its payload; the header `sha256` covers exactly the payload bytes.
//!
//! The catalog is intentionally small and fixed:
//! - `hvpkg-hello` v1.0.0 — a benign payload, `allowed_zones_mask = WORK | DISP`.
//! - `hvpkg-diag`  v1.0.0 — a diagnostics payload, `allowed_zones_mask = WORK`.
//! - `hvpkg-broken` v1.0.0 — a structurally valid header whose `sha256` does NOT match its
//!   payload (an intentionally tampered bundle used to prove pre-touch rejection).

use hv_abi::sha256;
use hv_abi::{PKG_MAGIC, PKG_NAME_MAX, PKG_VERSION, PKG_VERSION_MAX, PkgHeader};
use hv_abi::{PKG_ZONE_DISP, PKG_ZONE_WORK};

/// A fully-materialized `hvpkg` bundle (header + payload) sourced from the built-in catalog.
pub struct Bundle {
    /// `HVPKG01` manifest header (`name`/`pkg_version` already NUL-padded into the fixed arrays).
    pub header: PkgHeader,
    /// The exact payload bytes the header's `sha256` covers (or, for `hvpkg-broken`, fails to).
    pub payload: &'static [u8],
}

/// Shared `hvpkg-hello` / `hvpkg-diag` payload — a small deterministic byte string whose SHA-256
/// is computed at bundle-build time by `hv_abi::sha256` (identical to what the hypervisor's
/// `DomPkgOp(Register)` recomputes during validation).
const HELLO_PAYLOAD: &[u8] = b"HVOS_HVPKG_HELLO_PAYLOAD_v1";
const DIAG_PAYLOAD: &[u8] = b"HVOS_HVPKG_DIAG_PAYLOAD_v1";
const BROKEN_PAYLOAD: &[u8] = b"HVOS_HVPKG_BROKEN_PAYLOAD_v1";

/// NUL-pad `s` into a fixed-size byte array (`PkgHeader.name` / `pkg_version`).
fn pad<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let src = s.as_bytes();
    let n = src.len().min(N);
    out[..n].copy_from_slice(&src[..n]);
    out
}

/// Build a valid `HVPKG01` manifest for `name`/`version`/`zones` over `payload`.
fn manifest(name: &str, version: &str, zones: u32, payload: &[u8]) -> PkgHeader {
    PkgHeader {
        magic: PKG_MAGIC,
        version: PKG_VERSION,
        flags: 0,
        allowed_zones_mask: zones,
        payload_len: payload.len() as u32,
        name: pad::<PKG_NAME_MAX>(name),
        pkg_version: pad::<PKG_VERSION_MAX>(version),
        sha256: sha256(payload),
    }
}

/// The three deterministic catalog bundles, materialized on demand (the SHA-256 digests are
/// computed by `hv_abi::sha256` at first call, so no hard-coded digest can drift from the payload).
pub fn catalog() -> [Bundle; 3] {
    let hello = manifest(
        "hvpkg-hello",
        "1.0.0",
        PKG_ZONE_WORK | PKG_ZONE_DISP,
        HELLO_PAYLOAD,
    );
    let diag = manifest("hvpkg-diag", "1.0.0", PKG_ZONE_WORK, DIAG_PAYLOAD);

    // `hvpkg-broken`: valid magic/version/zones/name, but the stored digest is corrupted (flip one
    // byte of the true digest) so it never matches `BROKEN_PAYLOAD`. `PkgHeader::validate` and the
    // hypervisor `Register`/`Verify` must reject it before any state mutation.
    let mut broken = manifest("hvpkg-broken", "1.0.0", PKG_ZONE_WORK, BROKEN_PAYLOAD);
    broken.sha256[0] ^= 0xFF;

    [
        Bundle {
            header: hello,
            payload: HELLO_PAYLOAD,
        },
        Bundle {
            header: diag,
            payload: DIAG_PAYLOAD,
        },
        Bundle {
            header: broken,
            payload: BROKEN_PAYLOAD,
        },
    ]
}

/// Look up a bundle by name (exact match against the NUL-stripped `PkgHeader.name`).
pub fn find(name: &str) -> Option<Bundle> {
    catalog()
        .into_iter()
        .find(|b| b.header.name_bytes() == name.as_bytes())
}

/// Serialize a bundle's manifest into the on-wire `.hvpkg` header (104 bytes). The xtask side
/// appends `payload` after these bytes; dom0 keeps the catalog in-ROM and never concatenates.
#[allow(dead_code)]
pub fn header_bytes(bundle: &Bundle) -> [u8; 104] {
    let mut out = [0u8; 104];
    // SAFETY: PkgHeader is a repr(C) struct of plain integer/array fields with no padding; copying
    // its bytes is a faithful little-endian serialization of the manifest.
    let bytes: &[u8] = unsafe {
        core::slice::from_raw_parts(
            (&bundle.header as *const PkgHeader) as *const u8,
            core::mem::size_of::<PkgHeader>(),
        )
    };
    out.copy_from_slice(bytes);
    out
}

/// Concatenate a bundle's `HVPKG01` header and payload into a caller-supplied buffer, returning
/// the total byte length (104 + payload). Used by `hvpkg cache` to persist a bundle to `persist0`
/// and by `hvpkg install --offline` to re-read it. `buf` must hold at least `104 + payload.len()`.
pub fn bundle_bytes(bundle: &Bundle, buf: &mut [u8]) -> usize {
    let hdr = header_bytes(bundle);
    let total = hdr.len() + bundle.payload.len();
    buf[..hdr.len()].copy_from_slice(&hdr);
    buf[hdr.len()..total].copy_from_slice(bundle.payload);
    total
}

/// Split a cached `HVPKG01` bundle blob (header + payload) back into its `PkgHeader` and payload
/// slice for re-verification. Returns `None` if the blob is shorter than a `PkgHeader`.
pub fn parse_bundle(blob: &[u8]) -> Option<(PkgHeader, &[u8])> {
    if blob.len() < core::mem::size_of::<PkgHeader>() {
        return None;
    }
    // SAFETY: the blob is caller-provided bytes; a PkgHeader is repr(C) plain data. We validate
    // magic/version on the parsed header before trusting any of its fields.
    let header: PkgHeader = unsafe { core::ptr::read_unaligned(blob.as_ptr() as *const PkgHeader) };
    Some((header, &blob[core::mem::size_of::<PkgHeader>()..]))
}
