//! Spawn qemu-system-x86_64, poll the serial log, and decide pass/fail via
//! `crate::verdict`. Always kills and reaps the child before returning.

use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};
use std::process::{Child, Command, Stdio};
use std::result::Result as StdResult;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::verdict;

#[path = "../../crates/virtio-modern/src/vpn.rs"]
mod vpn;
#[path = "../../crates/virtio-modern/src/wg.rs"]
mod wg;

/// Standard OVMF UEFI firmware paths to search.
const OVMF_CODE_PATHS: &[&str] = &[
    "/usr/share/OVMF/OVMF_CODE_4M.fd",
    "/usr/share/OVMF/OVMF_CODE.fd",
    "/usr/share/edk2/ovmf/OVMF_CODE.fd",
    "/usr/share/ovmf/OVMF.fd",
];

/// Locate the OVMF UEFI firmware (OVMF_CODE.fd) on the host.
/// Returns the path if found, or an error message if not found and cannot be installed.
fn find_ovmf_code() -> StdResult<String, String> {
    for path in OVMF_CODE_PATHS {
        if std::path::Path::new(path).exists() {
            return Ok(path.to_string());
        }
    }
    // Try to install ovmf on Debian/Ubuntu/WSL2.
    if std::path::Path::new("/etc/debian_version").exists()
        || std::path::Path::new("/etc/ubuntu_version").exists()
    {
        eprintln!("OVMF firmware not found, attempting to install via apt-get...");
        let output = Command::new("apt-get")
            .args(["update", "&&", "apt-get", "install", "-y", "ovmf"])
            .output()
            .map_err(|e| format!("failed to spawn apt-get: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("apt-get install ovmf failed: {stderr}"));
        }
        // Re-check paths after installation.
        for path in OVMF_CODE_PATHS {
            if std::path::Path::new(path).exists() {
                return Ok(path.to_string());
            }
        }
    }
    Err(
        "OVMF UEFI firmware not found. Install ovmf package (e.g., 'sudo apt-get install ovmf')"
            .to_string(),
    )
}

/// APK package name for the test package.
const APK_PKG_NAME: &str = "hvos-hello";
/// APK package description.
const APK_PKG_DESC: &str = "Hello binary for hvos apk testing";
/// APK package version.
const APK_PKG_VERSION: &str = "1.0.0-r0";
/// HTTP path for the local Alpine APKINDEX.
pub const APK_INDEX_PATH: &str = "/alpine/v3.21/main/x86_64/APKINDEX.tar.gz";
/// HTTP path for the local `hvos-hello` APK package.
pub const APK_PKG_PATH: &str = "/alpine/v3.21/main/x86_64/hvos-hello-1.0.0-r0.apk";
/// Key filename under `/etc/apk/keys/` used to verify signatures.
const APK_SIGN_KEY_NAME: &str = "hvos-test@local.rsa.pub";

/// HTTP path for the `hvpkg` package index (card 39.1).
pub const HVPKG_INDEX_PATH: &str = "/pkg/index";
/// HTTP path prefix for deterministic `.hvpkg` bundle downloads: `/pkg/<name>-<ver>.hvpkg`.
pub const HVPKG_PKG_PREFIX: &str = "/pkg/";

/// `hvpkg` manifest magic (`b"HVPKG01\0"`, 8 bytes) and format version (card 39.0), mirroring
/// `hv_abi::PKG_MAGIC` / `hv_abi::PKG_VERSION` so the bytes served by `HttpResponder` are
/// byte-compatible with what `dom0`'s built-in `pkg_repo` catalog validates.
const HVPKG_MAGIC: [u8; 8] = *b"HVPKG01\0";
const HVPKG_VERSION: u32 = 1;
const HVPKG_NAME_MAX: usize = 32;
const HVPKG_VERSION_MAX: usize = 16;
const HVPKG_ZONE_WORK: u32 = 1 << 0;
const HVPKG_ZONE_VAULT: u32 = 1 << 1;
const HVPKG_ZONE_DISP: u32 = 1 << 2;

/// A deterministic `hvpkg` bundle: the 104-byte `PkgHeader` manifest followed by the payload.
struct HvpkgBundle {
    name: &'static str,
    version: &'static str,
    zones: u32,
    payload: &'static [u8],
}

/// The three deterministic `hvpkg` bundles the `/pkg/*` responder endpoints serve (card 39.1):
/// `hvpkg-hello` (WORK|DISP), `hvpkg-diag` (WORK), and an intentionally tampered-SHA256
/// `hvpkg-broken` (valid header, digest that does NOT match its payload).
const HVPKG_BUNDLES: &[HvpkgBundle] = &[
    HvpkgBundle {
        name: "hvpkg-hello",
        version: "1.0.0",
        zones: HVPKG_ZONE_WORK | HVPKG_ZONE_DISP,
        payload: b"HVOS_HVPKG_HELLO_PAYLOAD_v1",
    },
    HvpkgBundle {
        name: "hvpkg-diag",
        version: "1.0.0",
        zones: HVPKG_ZONE_WORK,
        payload: b"HVOS_HVPKG_DIAG_PAYLOAD_v1",
    },
    HvpkgBundle {
        name: "hvpkg-broken",
        version: "1.0.0",
        zones: HVPKG_ZONE_WORK,
        payload: b"HVOS_HVPKG_BROKEN_PAYLOAD_v1",
    },
];

fn hvpkg_pad<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let src = s.as_bytes();
    let n = src.len().min(N);
    out[..n].copy_from_slice(&src[..n]);
    out
}

/// Serialize `bundle` into a 104-byte `PkgHeader`. `tampered` corrupts the SHA-256 digest so the
/// resulting manifest validates its magic/version/zones but fails the payload digest check
/// (matching `dom0`'s built-in `hvpkg-broken` fixture).
fn hvpkg_header(bundle: &HvpkgBundle, tampered: bool) -> [u8; 104] {
    let mut digest = openssl_dgst_binary("-sha256", bundle.payload);
    if tampered {
        digest[0] ^= 0xFF;
    }
    let mut h = [0u8; 104];
    h[0..8].copy_from_slice(&HVPKG_MAGIC);
    h[8..12].copy_from_slice(&HVPKG_VERSION.to_le_bytes());
    h[12..16].copy_from_slice(&0u32.to_le_bytes()); // flags (reserved)
    h[16..20].copy_from_slice(&bundle.zones.to_le_bytes());
    h[20..24].copy_from_slice(&(bundle.payload.len() as u32).to_le_bytes());
    h[24..24 + HVPKG_NAME_MAX].copy_from_slice(&hvpkg_pad::<HVPKG_NAME_MAX>(bundle.name));
    h[56..56 + HVPKG_VERSION_MAX].copy_from_slice(&hvpkg_pad::<HVPKG_VERSION_MAX>(bundle.version));
    h[72..72 + 32].copy_from_slice(&digest);
    h
}

/// Full `.hvpkg` file bytes for a bundle: 104-byte header + payload.
fn hvpkg_bundle_bytes(bundle: &HvpkgBundle, tampered: bool) -> Vec<u8> {
    let mut out = hvpkg_header(bundle, tampered).to_vec();
    out.extend_from_slice(bundle.payload);
    out
}

/// The `/pkg/index` body: a deterministic line per bundle (`name version zones=W|D sha256=<prefix>`).
fn hvpkg_index_bytes() -> Vec<u8> {
    let mut index = String::new();
    for b in HVPKG_BUNDLES {
        let mut zones = String::new();
        for (bit, label) in [
            (HVPKG_ZONE_WORK, "WORK"),
            (HVPKG_ZONE_VAULT, "VAULT"),
            (HVPKG_ZONE_DISP, "DISP"),
        ] {
            if b.zones & bit != 0 {
                if !zones.is_empty() {
                    zones.push('|');
                }
                zones.push_str(label);
            }
        }
        let digest = openssl_dgst_binary("-sha256", b.payload);
        let tampered = b.name == "hvpkg-broken";
        use std::fmt::Write as _;
        if tampered {
            // A tampered bundle's served digest is the corrupted one (first byte flipped).
            let mut d = digest.clone();
            d[0] ^= 0xFF;
            let _ = write!(
                index,
                "{} {} zones={} sha256={}\n",
                b.name,
                b.version,
                zones,
                hex_encode(&d)
            );
        } else {
            let _ = write!(
                index,
                "{} {} zones={} sha256={}\n",
                b.name,
                b.version,
                zones,
                hex_encode(&digest)
            );
        }
    }
    // Card 40.2: append the four curated daily-driver bundles (htop/curl/nano/tmux), generated
    // deterministically by the shared catalog module so dom0's in-ROM catalog matches exactly.
    index.push_str(&super::catalog::index_lines());
    index.into_bytes()
}

/// Build a ustar tar archive from `(name, data, mode, typeflag)` entries.
/// When `end_of_archive` is false (like `abuild-tar --cut`), the two trailing
/// 512-byte zero blocks are omitted so another gzipped tar stream can follow.
fn tar_entries_typed(entries: &[(&str, &[u8], u32, u8)], end_of_archive: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for &(name, data, mode, typeflag) in entries {
        let mut header = [0u8; 512];
        assert!(name.len() <= 100, "tar entry name too long: {name}");
        let is_dir = typeflag == b'5';
        let size = if is_dir { 0 } else { data.len() };
        // Name (0..100)
        header[..name.len()].copy_from_slice(name.as_bytes());
        // Mode (100..108) - 7 octal digits + NUL
        let mode_str = format!("{:07o}\0", mode);
        header[100..108].copy_from_slice(mode_str.as_bytes());
        // UID / GID (108..124)
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        // Size (124..136) - 11 octal digits + NUL
        let size_str = format!("{:011o}\0", size);
        header[124..136].copy_from_slice(size_str.as_bytes());
        // Mtime (136..148) - deterministic timestamp (1700000000 = 0o14524705200)
        header[136..148].copy_from_slice(b"14524705200\0");
        // Checksum field (148..156) MUST be 8 ASCII spaces (0x20) before summing
        header[148..156].copy_from_slice(b"        ");
        // Typeflag (156) - '5' for directory, '0' for regular file, 'x' for PAX header
        header[156] = typeflag;
        // Magic (257..263) + Version (263..265)
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        // Uname / Gname
        header[265..269].copy_from_slice(b"root");
        header[297..301].copy_from_slice(b"root");

        // Compute unsigned byte sum and format as 6 octal digits + NUL + space
        let checksum: u32 = header.iter().map(|&b| b as u32).sum();
        let checksum_str = format!("{:06o}\0 ", checksum);
        header[148..156].copy_from_slice(checksum_str.as_bytes());

        out.extend_from_slice(&header);
        if !is_dir {
            out.extend_from_slice(data);
            let padding = (512 - (data.len() % 512)) % 512;
            out.extend_from_slice(&vec![0u8; padding]);
        }
    }
    if end_of_archive {
        out.extend_from_slice(&[0u8; 1024]);
    }
    out
}

fn tar_entries(entries: &[(&str, &[u8], u32)], end_of_archive: bool) -> Vec<u8> {
    let typed: Vec<_> = entries
        .iter()
        .map(|&(name, data, mode)| {
            let tf = if name.ends_with('/') { b'5' } else { b'0' };
            (name, data, mode, tf)
        })
        .collect();
    tar_entries_typed(&typed, end_of_archive)
}

/// Build a standard ustar tar archive with the two trailing 512-byte zero blocks.
fn tar(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    tar_entries(entries, true)
}

/// Build a ustar tar segment without end-of-archive blocks (`abuild-tar --cut` semantics).
fn tar_cut(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    tar_entries(entries, false)
}

/// Deterministic gzip compression using flate2 (mtime=0, OS=Unix).
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::GzBuilder::new()
        .mtime(0)
        .operating_system(3)
        .write(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(data)
        .expect("failed to write to gzip encoder");
    encoder.finish().expect("failed to finish gzip encoder")
}

/// Compute raw digest bytes using `openssl dgst -<alg> -binary` via stdin/stdout.
fn openssl_dgst_binary(alg: &str, data: &[u8]) -> Vec<u8> {
    let mut child = Command::new("openssl")
        .args(["dgst", alg, "-binary"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to spawn openssl dgst");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(data)
        .expect("failed to write to openssl stdin");
    let out = child
        .wait_with_output()
        .expect("failed to wait for openssl dgst");
    assert!(out.status.success(), "openssl dgst {alg} failed");
    out.stdout
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Build the signed `hvos-hello-1.0.0-r0.apk` package and also return its `control_gz`
/// stream (whose SHA-1 digest is the `C:Q1...` package checksum in `APKINDEX`).
fn hvos_hello_apk_parts() -> (Vec<u8>, Vec<u8>) {
    let script = b"#!/bin/sh\necho HVOS_ALPINE_HELLO_OK\n";
    let script_sha1 = hex_encode(&openssl_dgst_binary("-sha1", script));
    let pax_rec = format!("68 APK-TOOLS.checksum.SHA1={script_sha1}\n");
    assert_eq!(pax_rec.len(), 68);
    let data_tar = tar_entries_typed(
        &[
            ("usr/", b"", 0o755, b'5'),
            ("usr/bin/", b"", 0o755, b'5'),
            (
                "PaxHeader/usr/bin/hvos-hello",
                pax_rec.as_bytes(),
                0o644,
                b'x',
            ),
            ("usr/bin/hvos-hello", script, 0o755, b'0'),
        ],
        true,
    );
    let data_gz = gzip(&data_tar);
    let datahash = hex_encode(&openssl_dgst_binary("-sha256", &data_gz));
    let pkginfo = format!(
        "pkgname = {APK_PKG_NAME}\n\
         pkgver = {APK_PKG_VERSION}\n\
         pkgdesc = {APK_PKG_DESC}\n\
         url = https://alpinelinux.org\n\
         builddate = 1700000000\n\
         packager = hvos <hvos-test@local>\n\
         size = 4096\n\
         arch = x86_64\n\
         origin = {APK_PKG_NAME}\n\
         license = MIT\n\
         datahash = {datahash}\n"
    );
    let control_tar = tar_cut(&[(".PKGINFO", pkginfo.as_bytes(), 0o644)]);
    let control_gz = gzip(&control_tar);
    let sig = sign_apkindex_with_openssl(&control_gz);
    let sig_name = format!(".SIGN.RSA256.{APK_SIGN_KEY_NAME}");
    let sig_gz = gzip(&tar_cut(&[(&sig_name, &sig, 0o644)]));

    let mut apk = Vec::with_capacity(sig_gz.len() + control_gz.len() + data_gz.len());
    apk.extend_from_slice(&sig_gz);
    apk.extend_from_slice(&control_gz);
    apk.extend_from_slice(&data_gz);
    (apk, control_gz)
}

/// Build the `hvos-hello-1.0.0-r0.apk` package bytes.
#[allow(dead_code)]
pub fn hvos_hello_apk() -> Vec<u8> {
    hvos_hello_apk_parts().0
}

pub struct Opts {
    pub image: String,
    pub expects: Vec<String>,
    pub nots: Vec<String>,
    pub timeout_secs: u64,
    pub kvm: bool,
    pub extra: Vec<String>,
    pub name: String,
    /// Decoded scripted serial input (only with `--input`).
    pub input: Option<Vec<u8>>,
}

/// Exact bytes the host HTTP responder (card 21.2) sends for every connection.
pub const HOST_HTTP_RESPONSE: &[u8] =
    b"HTTP/1.0 200 OK\r\nContent-Length: 18\r\n\r\nHVOS_HOST_HTTP_OK\n";

/// Address inside QEMU's SLIRP network that the guest connects to (port 80) to reach the host
/// responder through `guestfwd`.
pub const GUESTFWD_ADDR: &str = "10.0.2.100";
/// Non-RFC1918 TEST-NET-3 destination used by the card 43.1 `sys-firewall` policy tests: the
/// host responder is reachable at this "external internet" address on ports 80, 22 (blocked by
/// default, allowed by `fw-rule add`) and 53 (DNS over TCP).
pub const GUESTFWD_EXT_ADDR: &str = "203.0.113.10";

/// Deterministic local HTTP responder bound on `127.0.0.1:0` (an ephemeral port, so parallel
/// `test-qemu` runs never collide). Every accepted connection is served on its own thread, so any
/// number of sequential or concurrent connections get the same fixed response.
struct HttpResponder {
    port: u16,
    /// Four distinct loopback listeners for the SLIRP `guestfwd` rules (legacy 10.0.2.100:80
    /// plus the card 43.1 external 203.0.113.10 ports 80/22/53); QEMU rejects duplicate
    /// host:port backends across rules.
    ports: [u16; 4],
    stop: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

/// Prebuilt deterministic local Alpine apk repository artifacts served by `HttpResponder`.
struct ApkRepo {
    index: Vec<u8>,
    pkg: Vec<u8>,
    /// `/pkg/index` body and `/pkg/<name>-<ver>.hvpkg` bytes (card 39.1), prebuilt once.
    hvpkg_index: Vec<u8>,
    hvpkg_bundles: Vec<(String, Vec<u8>)>,
}

impl ApkRepo {
    fn build() -> Self {
        let (pkg, control_gz) = hvos_hello_apk_parts();
        let index = apkindex_bytes_for(pkg.len(), &control_gz);
        let hvpkg_index = hvpkg_index_bytes();
        let hvpkg_bundles: Vec<(String, Vec<u8>)> = {
            let mut v: Vec<(String, Vec<u8>)> = HVPKG_BUNDLES
                .iter()
                .map(|b| {
                    (
                        format!("/pkg/{}-{}.hvpkg", b.name, b.version),
                        hvpkg_bundle_bytes(b, b.name == "hvpkg-broken"),
                    )
                })
                .collect();
            // Card 40.2: append the four curated daily-driver bundles so `/pkg/<name>-<ver>.hvpkg`
            // serves htop/curl/nano/tmux out of the box.
            for pkg in super::catalog::daily_drivers() {
                if let Some(bytes) = super::catalog::bundle_bytes_for(pkg.name, pkg.version) {
                    v.push((format!("/pkg/{}-{}.hvpkg", pkg.name, pkg.version), bytes));
                }
            }
            v
        };
        Self {
            index,
            pkg,
            hvpkg_index,
            hvpkg_bundles,
        }
    }
}

fn parse_request_line(req: &[u8]) -> (&str, bool) {
    let first_line = req
        .split(|&b| b == b'\r' || b == b'\n')
        .next()
        .unwrap_or(&[]);
    let line = std::str::from_utf8(first_line).unwrap_or("");
    let mut parts = line.split_whitespace();
    let _method = parts.next();
    let path = parts.next().unwrap_or("/");
    let is_http11 = parts.next().is_some_and(|v| v.contains("1.1"));
    (path, is_http11)
}

fn serve_conn(mut s: TcpStream, repo: Arc<ApkRepo>, stop: Arc<AtomicBool>) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(15)));
    let mut pending = Vec::new();
    let mut buf = [0u8; 512];
    // QEMU's `-netdev user,guestfwd=tcp:...:80-tcp:127.0.0.1:<port>` opens a single
    // persistent chardev TCP connection at startup and multiplexes sequential guest
    // requests over it. Keep reading HTTP/1.1 requests until EOF or responder shutdown;
    // close after a single HTTP/1.0 request so `read_to_end()` callers finish cleanly.
    while !stop.load(Ordering::Relaxed) {
        let header_end = loop {
            if let Some(pos) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                break Some(pos + 4);
            }
            if pending.len() >= 8192 || stop.load(Ordering::Relaxed) {
                break None;
            }
            match s.read(&mut buf) {
                Ok(0) => break None,
                Ok(n) => pending.extend_from_slice(&buf[..n]),
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break None,
            }
        };
        let Some(end) = header_end else {
            break;
        };
        let req: Vec<u8> = pending.drain(..end).collect();
        let (path, is_http11) = parse_request_line(&req);
        let proto = if is_http11 { "HTTP/1.1" } else { "HTTP/1.0" };
        let write_ok = match path {
            APK_INDEX_PATH => {
                let head = format!(
                    "{proto} 200 OK\r\nContent-Type: application/gzip\r\nContent-Length: {}\r\n\r\n",
                    repo.index.len()
                );
                s.write_all(head.as_bytes()).is_ok() && s.write_all(&repo.index).is_ok()
            }
            APK_PKG_PATH => {
                let head = format!(
                    "{proto} 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
                    repo.pkg.len()
                );
                s.write_all(head.as_bytes()).is_ok() && s.write_all(&repo.pkg).is_ok()
            }
            HVPKG_INDEX_PATH => {
                let head = format!(
                    "{proto} 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
                    repo.hvpkg_index.len()
                );
                s.write_all(head.as_bytes()).is_ok() && s.write_all(&repo.hvpkg_index).is_ok()
            }
            _ if path.starts_with(HVPKG_PKG_PREFIX) => {
                match repo.hvpkg_bundles.iter().find(|(p, _)| p == path) {
                    Some((_, bytes)) => {
                        let head = format!(
                            "{proto} 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
                            bytes.len()
                        );
                        s.write_all(head.as_bytes()).is_ok() && s.write_all(bytes).is_ok()
                    }
                    None => s.write_all(HOST_HTTP_RESPONSE).is_ok(),
                }
            }
            _ => s.write_all(HOST_HTTP_RESPONSE).is_ok(),
        };
        if !write_ok || s.flush().is_err() {
            break;
        }
        if !is_http11 {
            let _ = s.shutdown(Shutdown::Write);
            while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
            break;
        }
    }
}

impl HttpResponder {
    fn start() -> std::io::Result<Self> {
        let repo = Arc::new(ApkRepo::build());
        let stop = Arc::new(AtomicBool::new(false));
        let mut listeners = Vec::new();
        let mut ports = [0u16; 4];
        for slot in &mut ports {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            listener.set_nonblocking(true)?;
            *slot = listener.local_addr()?.port();
            listeners.push(listener);
        }
        let mut threads = Vec::new();
        for listener in listeners {
            let port = listener.local_addr()?.port();
            let repo = repo.clone();
            let flag = stop.clone();
            let thread = std::thread::spawn(move || {
                eprintln!("HttpResponder thread started, listening on port {}", port);
                while !flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((s, _)) => {
                            eprintln!("HttpResponder accepted connection");
                            let repo = repo.clone();
                            let conn_stop = flag.clone();
                            std::thread::spawn(move || serve_conn(s, repo, conn_stop));
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(e) => {
                            eprintln!("HttpResponder accept error: {}", e);
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
                eprintln!("HttpResponder thread exiting");
            });
            threads.push(thread);
        }
        Ok(Self {
            port: ports[0],
            ports,
            stop,
            threads,
        })
    }
}

impl Drop for HttpResponder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Local host UDP tunnel terminator for deterministic `sys-vpn` KVM gate testing (card 43.2).
///
/// `sys-vpn` is a WireGuard-style *tunnel compartment*: `dom0` encapsulates AppVM egress into
/// ChaCha20-Poly1305 data packets and relays them through the unprivileged `sys-vpn` domain
/// before they may reach `sys-firewall`/`sys-net`. This terminator gives the QEMU SLIRP network
/// a reachable UDP endpoint (the WireGuard default port 51820) so a gate can assert that a
/// tunneled UDP datagram actually transits `sys-net` and is delivered to the host — and, when
/// the kill-switch is engaged, that *zero* datagrams arrive.
pub struct UdpTunnelTerminator {
    pub port: u16,
    received: Arc<AtomicU64>,
    wg_handshakes: Arc<AtomicU64>,
    wg_decapped: Arc<AtomicU64>,
    wg_rejected: Arc<AtomicU64>,
    wg_replayed: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl UdpTunnelTerminator {
    /// Binds a `UdpSocket` on `127.0.0.1:0` and spawns a background real WireGuard
    /// (`Noise_IKpsk2`) UDP peer responder thread (Batch 49).
    ///
    /// - WireGuard Type 1 Handshake Initiations (`148 B`) are verified (`mac1`, Curve25519 DH,
    ///   static peer public key, monotonic TAI64N timestamp) and answered with a 92-byte Type 2
    ///   Handshake Response establishing real ChaCha20-Poly1305 transport session keys.
    /// - WireGuard Type 4 Transport Data datagrams are checked against the 2048-bit sliding
    ///   replay window, authenticated with the negotiated `rx_key`, verified against
    ///   `AllowedIPs`, and answered with an encrypted Type 4 inner IPv4+UDP reply carrying
    ///   `HVOS_WG_PEER_OK seq=<n> peer=203.0.113.2:<port>`.
    /// - Non-WireGuard datagrams (e.g. raw `wg-handshake` loopback smoke tests) are echoed as-is.
    ///
    /// Under `HVOS_SLIRP_EXT=1`, the bound port is advertised to `sys-net`'s DHCP client via
    /// SLIRP `bootfile=wg:<port>` so guests reach it over `203.0.113.2:<port>` -> `127.0.0.1:<port>`
    /// without colliding across parallel `-P 3` runs.
    pub fn start() -> std::io::Result<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.set_read_timeout(Some(Duration::from_millis(20)))?;
        let port = socket.local_addr()?.port();
        let received = Arc::new(AtomicU64::new(0));
        let wg_handshakes = Arc::new(AtomicU64::new(0));
        let wg_decapped = Arc::new(AtomicU64::new(0));
        let wg_rejected = Arc::new(AtomicU64::new(0));
        let wg_replayed = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let recv = received.clone();
        let handshakes = wg_handshakes.clone();
        let decapped = wg_decapped.clone();
        let rejected = wg_rejected.clone();
        let replayed = wg_replayed.clone();
        let flag = stop.clone();
        let mut buf = [0u8; 2048];
        let mut inner = [0u8; wg::WG_MAX_INNER_IPV4];
        let mut reply_inner = [0u8; wg::WG_MAX_INNER_IPV4];
        let mut sealed_reply = [0u8; wg::WG_MAX_TRANSPORT_PKT];
        let mut resp_msg = [0u8; wg::WG_HANDSHAKE_RESP_LEN];
        let mut responder = wg::WgResponder::new(
            wg::LOCAL_PEER_SERVER_PRIV,
            wg::x25519_public_key(&wg::LOCAL_PEER_CLIENT_PRIV),
            wg::LOCAL_PEER_PSK,
            wg::CidrV4 {
                addr: wg::LOCAL_PEER_CLIENT_ADDR,
                prefix: 32,
            },
        );
        let mut ephem_ctr = 1u64;
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buf) {
                    Ok((n, peer)) => {
                        recv.fetch_add(1, Ordering::Relaxed);
                        if n == wg::WG_HANDSHAKE_INIT_LEN
                            && buf[0] == wg::WG_MSG_HANDSHAKE_INIT
                            && buf[1..4] == [0, 0, 0]
                        {
                            let mut seed_in = [0u8; 24];
                            seed_in[0..8].copy_from_slice(&ephem_ctr.to_le_bytes());
                            ephem_ctr = ephem_ctr.wrapping_add(1);
                            let nanos = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_nanos() as u64)
                                .unwrap_or(0);
                            seed_in[8..16].copy_from_slice(&nanos.to_le_bytes());
                            seed_in[16..24].copy_from_slice(&(u64::from(port)).to_le_bytes());
                            let ephem_priv = wg::blake2s_256(&seed_in);
                            match responder.handle_handshake_init(
                                &buf[..n],
                                ephem_priv,
                                &mut resp_msg,
                            ) {
                                Ok(_) => {
                                    handshakes.fetch_add(1, Ordering::Relaxed);
                                    let _ = socket.send_to(&resp_msg, peer);
                                }
                                Err(wg::WgError::Replay) => {
                                    replayed.fetch_add(1, Ordering::Relaxed);
                                }
                                Err(_) => {
                                    rejected.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        } else if n >= wg::WG_KEEPALIVE_LEN
                            && buf[0] == wg::WG_MSG_TRANSPORT_DATA
                            && buf[1..4] == [0, 0, 0]
                        {
                            match responder.decrypt_ipv4(&buf[..n], &mut inner) {
                                Ok(0) => {
                                    // Authenticated empty keepalive.
                                }
                                Ok(inner_len) => {
                                    let seq = decapped.fetch_add(1, Ordering::Relaxed) + 1;
                                    let reply_text = format!(
                                        "HVOS_WG_PEER_OK seq={seq} peer=203.0.113.2:{port}\n"
                                    );
                                    if let Some(rlen) = wg::build_inner_ipv4_udp_reply(
                                        &inner[..inner_len],
                                        reply_text.as_bytes(),
                                        &mut reply_inner,
                                    ) && let Ok(sealed_len) = responder
                                        .encrypt_ipv4(&reply_inner[..rlen], &mut sealed_reply)
                                    {
                                        let _ = socket.send_to(&sealed_reply[..sealed_len], peer);
                                    }
                                }
                                Err(wg::WgError::Replay) => {
                                    replayed.fetch_add(1, Ordering::Relaxed);
                                }
                                Err(_) => {
                                    rejected.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        } else {
                            // Legacy non-WG echo path for loopback smoke tests.
                            let _ = socket.send_to(&buf[..n], peer);
                        }
                    }
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
        });
        Ok(Self {
            port,
            received,
            wg_handshakes,
            wg_decapped,
            wg_rejected,
            wg_replayed,
            stop,
            thread: Some(thread),
        })
    }

    #[allow(dead_code)]
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub fn wg_handshakes(&self) -> u64 {
        self.wg_handshakes.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub fn wg_decapped(&self) -> u64 {
        self.wg_decapped.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub fn wg_rejected(&self) -> u64 {
        self.wg_rejected.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub fn wg_replayed(&self) -> u64 {
        self.wg_replayed.load(Ordering::Relaxed)
    }
}

impl Drop for UdpTunnelTerminator {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub struct Result {
    pub ok: bool,
    pub missing: Vec<String>,
    pub forbidden: Vec<String>,
    pub log_path: String,
}

/// Decode the escapes `\r`, `\n` and `\\` in `--input` text.
/// Any other escape (or a trailing backslash) is an error.
pub fn decode_input(text: &str) -> StdResult<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('\\') => out.push(b'\\'),
            Some(o) => return Err(format!("unknown escape \\{o} in --input")),
            None => return Err("trailing backslash in --input".to_string()),
        }
    }
    Ok(out)
}

/// Size of the per-run host persistence disk (card 22.2).
pub const PERSIST_DISK_BYTES: u64 = 32 * 1024 * 1024;
/// Default NVMe persistence disk size for interactive `cargo xtask live-gui` (2048 MiB / 2 GiB).
pub const LIVE_GUI_PERSIST_DISK_BYTES: u64 = 2048 * 1024 * 1024;

/// Create (or truncate back to zeros) the per-run persistence disk image `path`: a sparse raw
/// file of `PERSIST_DISK_BYTES` zero bytes, with the card-41.1 CoW (`43000..47096`) and `/home`
/// (`47096..55288`) ext4 slice images spliced in at their LBA offsets. The name embeds `--name`,
/// so parallel workers never share an image.
///
/// `run` (interactive `cargo xtask run-qemu`) goes through [`ensure_run_persist_image`] instead:
/// the image name is fixed per VM (`vm-template-test`, `vm-cow-overlay-test`, ...), so it is
/// *reused* across runs and only the missing (zeroed) slice regions are re-spliced.
pub fn create_persist_image(path: &str) -> std::io::Result<()> {
    create_persist_image_sized(path, PERSIST_DISK_BYTES)
}

fn create_persist_image_sized(path: &str, bytes: u64) -> std::io::Result<()> {
    let _ = fs::remove_file(path);
    let f = fs::File::create(path)?;
    f.set_len(bytes)?;
    // Card 41.1: splice the pre-formatted CoW + /home slice images in place (if built) so [WORK]
    // AppVMs can bind persistent overlay slices without dom0 embedding the image bytes.
    splice_pristine_slices(path, bytes, true).map(|_| ())
}

/// Card 41.1 CoW upperdir slice: `persist0` LBA `43000..47096`, pre-formatted ext4 (`upper/`,
/// `work/`) built by `iso::build_cow_slice_images` into `target/linux-guest/cow-slice.img`.
const COW_SLICE_FILE: &str = "cow-slice.img";
const COW_SPLICE_LBA: u64 = 43_000;
const COW_SPLICE_SECTORS: u64 = 4_096;
/// Card 41.1 `/home` slice: `persist0` LBA `47096..55288`, pre-formatted ext4.
const HOME_SLICE_FILE: &str = "home-slice.img";
const HOME_SPLICE_LBA: u64 = 47_096;
const HOME_SPLICE_SECTORS: u64 = 8_192;
/// Smallest `persist0` (in sectors) holding both slices; below this dom0's `[WORK]` bind cannot
/// map them, so the image never carries them.
pub const SLICE_DISK_MIN_SECTORS: u64 = HOME_SPLICE_LBA + HOME_SPLICE_SECTORS;

/// `(slice image, LBA, sectors)` in splice order.
const SLICES: [(&str, u64, u64); 2] = [
    (COW_SLICE_FILE, COW_SPLICE_LBA, COW_SPLICE_SECTORS),
    (HOME_SLICE_FILE, HOME_SPLICE_LBA, HOME_SPLICE_SECTORS),
];

/// ext4 superblock magic `0xEF53` (little-endian `[0x53, 0xEF]`): the superblock is 1024 bytes into
/// the filesystem and `s_magic` is at offset 56 inside it.
const EXT4_MAGIC_OFFSET: u64 = 1_024 + 56;
const EXT4_MAGIC: [u8; 2] = [0x53, 0xEF];

/// Persistent image `run` boots: `target/qemu-test/<name>-persist.img` (reused across runs).
pub fn run_persist_path(name: &str) -> String {
    format!("target/qemu-test/{name}-persist.img")
}

/// Make sure `path` exists as a `PERSIST_DISK_BYTES` image whose CoW and `/home` regions carry a
/// pristine ext4 filesystem, then return it.
///
/// Unlike [`create_persist_image`] a missing image is *not* recreated on every launch: the guest
/// keeps its upperdir and `/home` between two `run-qemu` launches of the same VM. When a slice
/// region holds no ext4 superblock (never spliced, truncated, or zeroed) it is re-spliced from the
/// pristine image; everything else — snapshots (`0..39999`), `PKGCACHE` (`40000..42148`) and a
/// healthy slice's own contents — is left untouched.
pub fn ensure_run_persist_image(path: &str) -> std::io::Result<()> {
    const BYTES: u64 = PERSIST_DISK_BYTES;
    let p = std::path::Path::new(path);
    if let Some(dir) = p.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }
    let mut created = false;
    match fs::metadata(p) {
        Ok(m) if m.is_file() => {
            let len = m.len();
            if len < BYTES {
                // Grow (never shrink: a live-GUI image is 2 GiB and still slice-compatible) and
                // re-splice only what the new tail cannot hold.
                fs::OpenOptions::new().write(true).open(p)?.set_len(BYTES)?;
            }
        }
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{path} is not a regular file"),
            ));
        }
        Err(_) => {
            fs::File::create(p)?.set_len(BYTES)?;
            created = true;
        }
    }
    let spliced = splice_pristine_slices(path, fs::metadata(p)?.len(), created)?;
    for (i, (name, lba, sectors)) in SLICES.iter().enumerate() {
        if !spliced[i] {
            let cap = fs::metadata(p)?.len() / 512;
            return Err(std::io::Error::other(format!(
                "{}: [{}..{}) has no ext4 superblock and no pristine {} to splice \
                 (persist0 holds {cap} sectors, need {})",
                path,
                lba,
                lba + sectors,
                name,
                SLICE_DISK_MIN_SECTORS
            )));
        }
    }
    Ok(())
}

/// Write each card-41.1 slice image into its region of the raw disk `path` and report, per slice in
/// [`SLICES`] order, whether the region now holds a pristine ext4 filesystem.
///
/// With `force` every slice image that exists on the host is written. Without it a region is only
/// written when it carries no ext4 superblock — the guest's own writes (a populated upperdir, a
/// real `/home`) are otherwise preserved. A missing slice image never counts as ok; a disk too
/// small to hold a region at all is reported `ok` (dom0 refuses the bind on its own).
fn splice_pristine_slices(path: &str, bytes: u64, force: bool) -> std::io::Result<[bool; 2]> {
    use std::io::{Seek, SeekFrom};
    let mut ok = [false; 2];
    for (i, (name, lba, sectors)) in SLICES.iter().enumerate() {
        if bytes / 512 < lba + sectors {
            ok[i] = true;
            continue;
        }
        let img = std::path::Path::new("target/linux-guest").join(name);
        let data = match fs::read(&img) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if (data.len() as u64) < sectors * 512 {
            return Err(std::io::Error::other(format!(
                "{}: {} bytes, want {} ({} sectors)",
                img.display(),
                data.len(),
                sectors * 512,
                sectors
            )));
        }
        let mut w = fs::OpenOptions::new().write(true).read(true).open(path)?;
        if !force && region_has_ext4(&mut w, *lba)? {
            ok[i] = true;
            continue;
        }
        w.seek(SeekFrom::Start(lba * 512))?;
        w.write_all(&data)?;
        ok[i] = region_has_ext4(&mut w, *lba)?;
    }
    Ok(ok)
}

/// Does sector `lba` of `f` hold an ext4 superblock (`0xEF53` at filesystem byte `1024 + 56`)?
fn region_has_ext4(f: &mut fs::File, lba: u64) -> std::io::Result<bool> {
    use std::io::{Seek, SeekFrom};
    let mut magic = [0u8; 2];
    f.seek(SeekFrom::Start(lba * 512 + EXT4_MAGIC_OFFSET))?;
    f.read_exact(&mut magic)?;
    Ok(magic == EXT4_MAGIC)
}

/// True when the run asks for the full `alpine-xfce` template (`HVOS_GUI_TEMPLATE=xfce`), which
/// replaces the fast `hvos_gui=openbox` `gui-rootfs.ext4` with `xfce-rootfs.ext4` in the read-only
/// `gui0` slot (card 42.2).
pub fn gui_template_is_xfce() -> bool {
    std::env::var("HVOS_GUI_TEMPLATE")
        .map(|v| v.eq_ignore_ascii_case("xfce"))
        .unwrap_or(false)
}

/// True when the run asks for the Debian 13 `trixie` glibc template (`HVOS_GUI_TEMPLATE=debian`),
/// which attaches `target/debian-trixie/trixie-rootfs.ext4` as the read-only `gui0` drive
/// (card 44.0) so `vm-template clone debian-13 work` AppVMs can overlay it.
pub fn gui_template_is_debian() -> bool {
    std::env::var("HVOS_GUI_TEMPLATE")
        .map(|v| v.eq_ignore_ascii_case("debian"))
        .unwrap_or(false)
}

/// Path of the GUI template rootfs attached as the read-only `gui0` drive, when it exists on disk.
fn gui_rootfs_image() -> Option<&'static str> {
    let p = if gui_template_is_debian() {
        crate::debian_trixie::DEBIAN_ROOTFS_OUT
    } else if gui_template_is_xfce() {
        crate::alpine_gui::XFCE_ROOTFS_OUT
    } else {
        crate::alpine_gui::GUI_ROOTFS_OUT
    };
    std::path::Path::new(p).exists().then_some(p)
}

/// True when `extra` re-selects a real QEMU display (`--qemu-arg -display --qemu-arg gtk`), i.e.
/// the operator is driving the machine interactively instead of a scripted headless gate.
fn display_is_interactive(extra: &[String]) -> bool {
    extra
        .iter()
        .enumerate()
        .filter(|(_, a)| a.as_str() == "-display")
        .any(|(i, _)| extra.get(i + 1).map(String::as_str).unwrap_or("") != "none")
}

/// Host audio driver for the AC97 controller (card 42.2): probe `pa`, `pipewire`, `sdl`, `alsa` in
/// that order and fall back to `none` when no audio daemon is reachable. `HVOS_AUDIO_BACKEND`
/// overrides the probe (`none`, `pa`, `pipewire`, `sdl`, `alsa`).
pub fn detect_audio_backend() -> &'static str {
    if let Ok(v) = std::env::var("HVOS_AUDIO_BACKEND") {
        return match v.to_ascii_lowercase().as_str() {
            "pa" | "pulse" | "pulseaudio" => "pa",
            "pipewire" | "pw" => "pipewire",
            "sdl" => "sdl",
            "alsa" => "alsa",
            _ => "none",
        };
    }
    let rt = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let has = |name: &str| rt.as_ref().is_some_and(|d| d.join(name).exists());
    // PulseAudio (also served by PipeWire's pulse shim) — the lowest-latency default.
    if std::env::var_os("PULSE_SERVER").is_some() || has("pulse/native") {
        return "pa";
    }
    // Native PipeWire socket; only usable when QEMU itself was built with the backend.
    if (std::env::var_os("PIPEWIRE_REMOTE").is_some() || has("pipewire-0"))
        && qemu_audio_driver_supported("pipewire")
    {
        return "pipewire";
    }
    // SDL audio needs an SDL video session to initialise at all.
    if (std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some())
        && qemu_audio_driver_supported("sdl")
    {
        return "sdl";
    }
    if std::path::Path::new("/dev/snd").exists() && qemu_audio_driver_supported("alsa") {
        return "alsa";
    }
    "none"
}

/// Whether this `qemu-system-x86_64` binary reports `driver` in `-audiodev help` (so selecting it
/// cannot abort at startup on a QEMU built without that backend).
fn qemu_audio_driver_supported(driver: &str) -> bool {
    Command::new("qemu-system-x86_64")
        .args(["-audiodev", "help"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == driver)
        })
        .unwrap_or(false)
}

/// `-audiodev` argument string for `driver` (PulseAudio's buffer is raised to 40 ms so short
/// guest PCM periods do not underrun the host sink).
fn audio_device_arg(driver: &str) -> String {
    if driver == "pa" {
        "pa,id=snd0,out.buffer-length=40000".to_string()
    } else {
        format!("{driver},id=snd0")
    }
}

fn build_args(
    opts: &Opts,
    log_path: &str,
    in_path: Option<&str>,
    http_ports: [u16; 4],
    udp_port: u16,
    persist_path: &str,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-display".into(),
        "none".into(),
        "-no-reboot".into(),
        "-rtc".into(),
        "base=utc".into(),
    ];
    if !opts.extra.iter().any(|a| a == "-m") {
        args.push("-m".into());
        args.push("512M".into());
    }
    match in_path {
        Some(inp) => {
            args.push("-chardev".into());
            args.push(format!("file,id=ser0,path={log_path},input-path={inp}"));
            args.push("-serial".into());
            args.push("chardev:ser0".into());
        }
        None => {
            args.push("-serial".into());
            args.push(format!("file:{log_path}"));
        }
    }
    args.push("-device".into());
    args.push("isa-debug-exit,iobase=0xf4,iosize=0x04".into());

    let has_machine = opts
        .extra
        .iter()
        .any(|a| a == "-M" || a == "-machine" || a.starts_with("-M="));
    if opts.image.ends_with(".iso") {
        args.push("-cdrom".into());
        args.push(opts.image.clone());
        if !has_machine {
            args.push("-M".into());
            args.push("q35".into());
        }
    } else {
        args.push("-drive".into());
        args.push(format!("format=raw,file={}", opts.image));
    }

    // Host uplink NIC (card 21.0): legacy virtio-net on QEMU user networking (SLIRP); each QEMU
    // process gets its own private 10.0.2.0/24 network. Card 21.2 adds a `guestfwd` so the guest
    // reaches the host HTTP responder at 10.0.2.100:80; the only host port involved is the
    // responder's ephemeral 127.0.0.1 listener, so `-P 3` runs cannot collide (no `hostfwd`).
    if !opts.extra.iter().any(|a| a == "-netdev") {
        let ext_slirp = std::env::var("HVOS_SLIRP_EXT").is_ok_and(|v| v == "1");
        let [p0, p1, p2, _p3] = http_ports;
        if ext_slirp {
            // Card 43.1 gate: SLIRP network moved to non-RFC1918 TEST-NET-3 so the firewall's
            // default RFC1918 block does not also block the external HTTP/DNS responders.
            // Card 45.3 advertises the live host `UdpTunnelTerminator` ephemeral loopback port in
            // SLIRP's BOOTP `bootfile=wg:<port>` so `sys-net` DHCP discovers it cleanly and guest
            // WireGuard UDP datagrams sent to `203.0.113.2:<port>` transit SLIRP -> `127.0.0.1:<port>`.
            let bootfile = if udp_port != 0 {
                format!(",bootfile=wg:{udp_port}")
            } else {
                String::new()
            };
            args.push("-netdev".into());
            args.push(format!(
                "user,id=net0,net=203.0.113.0/24{bootfile},guestfwd=tcp:{GUESTFWD_EXT_ADDR}:80-tcp:127.0.0.1:{p0},guestfwd=tcp:{GUESTFWD_EXT_ADDR}:22-tcp:127.0.0.1:{p1},guestfwd=tcp:{GUESTFWD_EXT_ADDR}:53-tcp:127.0.0.1:{p2}"
            ));
        } else {
            args.push("-netdev".into());
            args.push(format!(
                "user,id=net0,guestfwd=tcp:{GUESTFWD_ADDR}:80-tcp:127.0.0.1:{p0}"
            ));
        }
        args.push("-device".into());
        args.push("virtio-net-pci,netdev=net0,disable-modern=on".into());
    }

    // Host persistence disk (card 22.2): legacy virtio-blk the hypervisor drives itself
    // (`Hc::HostBlkIo`), backed by this run's private raw image.
    args.push("-drive".into());
    args.push(format!(
        "file={persist_path},if=none,id=persist0,format=raw"
    ));
    args.push("-device".into());
    args.push("virtio-blk-pci,drive=persist0,disable-modern=on".into());

    // Secondary read-only GUI rootfs disk (card 32.0): exposed as `/dev/vdb` on `[GUI]` / `[DISP]`
    // domains via `DISK_ATTACH_GUI_RO` without consuming guest or boot RAM. Card 42.2: an
    // `HVOS_GUI_TEMPLATE=xfce` run attaches the full `xfce-rootfs.ext4` (`alpine-xfce`) instead.
    if let Some(rootfs) = gui_rootfs_image() {
        args.push("-drive".into());
        args.push(format!(
            "file={rootfs},if=none,id=gui0,format=raw,readonly=on"
        ));
        args.push("-device".into());
        args.push("virtio-blk-pci,drive=gui0,disable-modern=on".into());
    }
    // Optional second read-only template disk (`deb0`) so an `HVOS_GUI_TEMPLATE=xfce` integration
    // session (card 45.4) can also boot `debian-13` AppVMs when `HVOS_ATTACH_DEBIAN=1` is set.
    if gui_template_is_xfce()
        && std::env::var("HVOS_ATTACH_DEBIAN")
            .map(|v| v == "1")
            .unwrap_or(false)
        && std::path::Path::new(crate::debian_trixie::DEBIAN_ROOTFS_OUT).exists()
    {
        args.push("-drive".into());
        args.push(format!(
            "file={},if=none,id=deb0,format=raw,readonly=on",
            crate::debian_trixie::DEBIAN_ROOTFS_OUT
        ));
        args.push("-device".into());
        args.push("virtio-blk-pci,drive=deb0,disable-modern=on".into());
    }

    // Host audio controller (card 33.2 / 42.2): Intel 82801AA AC97 (`8086:2415`). Headless CI gates
    // (scripted `-display none` runs) keep `-audiodev none` so they stay deterministic and free of
    // host sound daemons; an interactive run (`--qemu-arg -display --qemu-arg gtk`) probes for a
    // real backend (`pa`/`pipewire`/`sdl`/`alsa`) so `virtio-snd` output reaches the host speakers.
    if !opts.extra.iter().any(|a| a == "-audiodev") {
        let driver = if display_is_interactive(&opts.extra) {
            detect_audio_backend()
        } else {
            "none"
        };
        args.push("-audiodev".into());
        args.push(audio_device_arg(driver));
        args.push("-device".into());
        args.push("AC97,audiodev=snd0".into());
    }

    if opts.kvm {
        args.push("-accel".into());
        args.push("kvm".into());
        args.push("-cpu".into());
        args.push("host".into());
        if !opts.extra.iter().any(|a| a == "-smp") {
            args.push("-smp".into());
            args.push("1".into());
        }
    }

    args.extend(opts.extra.iter().cloned());
    args
}

/// Deterministic RSA-2048 private key (PKCS#8 PEM) for APKINDEX signing.
#[allow(dead_code)]
const TEST_APK_PRIVKEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDfQquErAwZ9GnE\nEQNCwy+9efn0Wd6wSd3y0HnH1P4jsXO/QyoUekguXRPMq2ZXPEym4R9+hebNkAcT\nM3ttzQ4LK5OpMrawqP7Tf778hlml8SdtQkb3+RBy6L+kfqzwK/geY5c16wO0pU6r\nkhdYj37vITvLZzMVslCQsUBySpp5jo4E8KPt1HNYGUaw3wnJ8r7FgbYVGOUTRwWR\nsTv4X0uE97hWEmxFaWiwpqgWFKoSAtYaX6ptctEwx0HsNcVO8o5ezdT1vy/2ctkc\ntdBPOoNg+JMXRYOCTTY2xn+kQTe8wSOWwvi3Nv1POjDD1/xgxZQ8gs3ZhrsTXLzd\nOZSBiY8BAgMBAAECggEAFwLNYFWGQseS/iMdwawR99bCWTnJDsTyRBRSNPNCRWYF\nDs3KoMUwutybjZEN8YhUwy95WkZNUVsaq5M3EcxcefDCHaKNO1yTtTNZuTfUthqK\nrIN0AptwY1OTaw4mX3O8tU8g9uzz2xLdrqfWUamqlNWJTu/iT0ZrcNpgENeZH9WN\nDBSrERnA+cm/RVKQtGCWPUw41pL6rwsoqPRR5oNvvLMtl1VCgiBLp3b/tcxKHjax\nILJbL6VGtgHjgNpKf3WCB5/LXmB/zH36Sd73ajy37UX6Q/HMRxairH7aCprIICWq\nw0CVdbCl03/t07SnfFkg7YB7xrMUVvPfv6wZ7oYbUQKBgQDvwQ/qDYlT6iyeL+Pt\nJ1VwE6vZxDeiXsisviM1t7kvpbb+sBsCu307P/6ODR1zcYM2qVfKbKFxBrTIcbC/\nYsY/WtN+y6w8GhcTA3y6B/+t1c3z2KXp5t/kapcn4l8YCVXOIKLxjBvMCTAuDbY0\nY2B8UgaD1ptc9fjo4wl1ecRZ6QKBgQDuY38hQVAYGpDpTxVRczNw3X8uCz841Ni1\nxSAaZv154q+ZEGI8wXFkaZxue3WXdZz9xHxL5v2vcFfUaw4Xab4ZGU2JAlnksSIl\nl2iLhXb+Nbd9+0O7uISbr8wj3Y5z1wO4fsgL24XvY74RKjfU0ZHN2K0cnFJ2K45h\nmuVe1qbFWQKBgQC+OmHFJE5k3XXfYUIoZcAdeA4vb8dwtmHk5cwMECUIECUc+V/F\nEDvx6fmwfelzMoqYsU5t1zlU86w3KjXB9L41gHw0q6eR3GWYeXjaJgSQygZqRuiF\nqODWXFhole07phSFw1Fl8/QONPAcala6RGtG2NJAguOso6GGLrXPlvjbGQKBgAyY\nt1QDhn7vkG6znhXCt5okKh89uuZ+4MCiHPMoNAanws2cvwQk2KAMsJZp8anCLjx+\nkG7WUttdXVa9HW6BSOk8nAs8U5GxBnPkD0MoF0SRhBOlHkwiEOfFH01Z3LgkSW8L\nS/jMbcRbieSQTYjyVfkBlQwo+naCELD5pVsgjolpAoGBANO9roo9gnqJQstNASYJ\n1mMxjBgxZqezDNrlgC1lCoEnnCVX+mGaNAI4mh2KcTCVHA90Dh3im/QJKmqjZH6G\n9W9mAOVw8U+kqjnBFLdi21c2+nG5M/l58DLdTb+xK4F8ta7c524WdWQuDFr8AwVy\nIKf2Gz8U37Ms25B2SvU2f7WS\n-----END PRIVATE KEY-----";

/// Deterministic RSA-2048 public key (SPKI PEM) for guest verification.
#[allow(dead_code)]
const TEST_APK_PUBKEY_PEM: &str = "-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA30KrhKwMGfRpxBEDQsMv\nvXn59FnesEnd8tB5x9T+I7Fzv0MqFHpILl0TzKtmVzxMpuEffoXmzZAHEzN7bc0O\nCyuTqTK2sKj+03++/IZZpfEnbUJG9/kQcui/pH6s8Cv4HmOXNesDtKVOq5IXWI9+\n7yE7y2czFbJQkLFAckqaeY6OBPCj7dRzWBlGsN8JyfK+xYG2FRjlE0cFkbE7+F9L\nhPe4VhJsRWlosKaoFhSqEgLWGl+qbXLRMMdB7DXFTvKOXs3U9b8v9nLZHLXQTzqD\nYPiTF0WDgk02NsZ/pEE3vMEjlsL4tzb9Tzoww9f8YMWUPILN2Ya7E1y83TmUgYmP\nAQIDAQAB\n-----END PUBLIC KEY-----";

/// Build the deterministic local `APKINDEX.tar.gz` for `hvos-hello` (card 24.2).
///
/// In apk-tools v2, `.SIGN.RSA256.<keyname>` signs the **compressed bytes** of the second gzip
/// member (`unsigned_gz`) with RSA-SHA256 (`abuild-sign` semantics), wrapped in a cut ustar
/// member (`abuild-tar --cut`) concatenated before `unsigned_gz`.
fn apkindex_bytes_for(apk_len: usize, control_gz: &[u8]) -> Vec<u8> {
    let sha1 = openssl_dgst_binary("-sha1", control_gz);
    let c_b64 = base64_encode(&sha1);
    let idx = format!(
        "C:Q1{c_b64}\n\
         P:{APK_PKG_NAME}\n\
         V:{APK_PKG_VERSION}\n\
         A:x86_64\n\
         S:{apk_len}\n\
         I:4096\n\
         T:{APK_PKG_DESC}\n\
         U:https://alpinelinux.org\n\
         L:MIT\n\
         o:{APK_PKG_NAME}\n\
         m:hvos <hvos-test@local>\n\
         t:1700000000\n\
         \n"
    );
    let unsigned_gz = gzip(&tar(&[
        ("DESCRIPTION", b"hvos deterministic local apk repo\n", 0o644),
        ("APKINDEX", idx.as_bytes(), 0o644),
    ]));
    let sig = sign_apkindex_with_openssl(&unsigned_gz);
    let sig_name = format!(".SIGN.RSA256.{APK_SIGN_KEY_NAME}");
    let sig_gz = gzip(&tar_cut(&[(&sig_name, &sig, 0o644)]));
    let mut out = Vec::with_capacity(sig_gz.len() + unsigned_gz.len());
    out.extend_from_slice(&sig_gz);
    out.extend_from_slice(&unsigned_gz);
    out
}

/// Build the deterministic local `APKINDEX.tar.gz` bytes.
#[allow(dead_code)]
pub fn apkindex_bytes() -> Vec<u8> {
    let (pkg, control_gz) = hvos_hello_apk_parts();
    apkindex_bytes_for(pkg.len(), &control_gz)
}

/// Sign data with OpenSSL using RSA-SHA256 (process- and thread-safe temp paths).
fn sign_apkindex_with_openssl(compressed_bytes: &[u8]) -> Vec<u8> {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let key_path = std::env::temp_dir().join(format!("hvos_apk_priv_{pid}_{seq}.pem"));
    std::fs::write(&key_path, TEST_APK_PRIVKEY_PEM).expect("failed to write private key");

    let mut child = Command::new("openssl")
        .args(["dgst", "-sha256", "-sign", key_path.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to spawn openssl");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(compressed_bytes)
        .expect("failed to write data to openssl stdin");
    let out = child
        .wait_with_output()
        .expect("failed to wait for openssl");
    let _ = std::fs::remove_file(&key_path);
    assert!(out.status.success(), "openssl dgst -sha256 -sign failed");
    out.stdout
}

fn read_log(path: &str) -> String {
    match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => String::new(),
    }
}

/// Run QEMU and evaluate the serial log against the expects/nots.
///
/// Returns a `Result`. The child is always killed and reaped before
/// returning. On failure the caller is expected to print the missing /
/// forbidden strings, the last 40 log lines, and the log path.
/// Options for `cargo xtask live-gui` (card 25.3).
#[derive(Debug, PartialEq, Eq)]
pub struct LiveGuiOpts {
    pub vnc: bool,
    pub gui: bool,
    pub font_scale: u8,
    pub persist: bool,
    pub kvm: bool,
    pub build: bool,
    pub dry_run: bool,
    pub help: bool,
}

pub fn parse_live_gui_args(args: &[String]) -> StdResult<LiveGuiOpts, String> {
    let mut vnc = false;
    let mut gui = false;
    let mut font_scale = 1u8;
    let mut persist = true;
    let mut no_kvm = false;
    let mut build = false;
    let mut dry_run = false;
    let mut help = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => help = true,
            "--gtk" => vnc = false,
            "--vnc" => vnc = true,
            "--gui" => gui = true,
            "--persist" => persist = true,
            "--no-persist" => persist = false,
            "--no-kvm" => no_kvm = true,
            "--build" => build = true,
            "--dry-run" => dry_run = true,
            "--font-scale" => {
                i += 1;
                if i >= args.len() {
                    return Err("--font-scale requires 1 or 2".into());
                }
                match args[i].as_str() {
                    "1" => font_scale = 1,
                    "2" => font_scale = 2,
                    other => {
                        return Err(format!("invalid --font-scale: {other} (expected 1 or 2)"));
                    }
                }
            }
            other => return Err(format!("unknown option: {other}")),
        }
        i += 1;
    }
    let kvm = !no_kvm
        && fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/kvm")
            .is_ok();
    Ok(LiveGuiOpts {
        vnc,
        gui,
        font_scale,
        persist,
        kvm,
        build,
        dry_run,
        help,
    })
}

fn live_gui_qemu_args(opts: &LiveGuiOpts, http_port: u16, persist_path: &str) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-M".into(),
        "q35".into(),
        "-m".into(),
        "4096M".into(),
        "-rtc".into(),
        "base=utc".into(),
        "-smp".into(),
        "4".into(),
        "-no-reboot".into(),
        "-serial".into(),
        "mon:stdio".into(),
        "-device".into(),
        "isa-debug-exit,iobase=0xf4,iosize=0x04".into(),
        "-cdrom".into(),
        "target/hvos.iso".into(),
        "-netdev".into(),
        format!("user,id=net0,guestfwd=tcp:{GUESTFWD_ADDR}:80-tcp:127.0.0.1:{http_port}"),
        "-device".into(),
        "virtio-net-pci,netdev=net0,disable-modern=on".into(),
        "-drive".into(),
        format!("file={persist_path},if=none,id=nvme0,format=raw"),
        "-device".into(),
        "nvme,serial=hvos0,drive=nvme0".into(),
    ];
    if let Some(rootfs) = gui_rootfs_image() {
        args.push("-drive".into());
        args.push(format!(
            "file={rootfs},if=none,id=gui0,format=raw,readonly=on"
        ));
        args.push("-device".into());
        args.push("virtio-blk-pci,drive=gui0,disable-modern=on".into());
    }
    // Optional second read-only template disk (`deb0`) so an `HVOS_GUI_TEMPLATE=xfce` integration
    // session (card 45.4) can also boot `debian-13` AppVMs when `HVOS_ATTACH_DEBIAN=1` is set.
    if gui_template_is_xfce()
        && std::env::var("HVOS_ATTACH_DEBIAN")
            .map(|v| v == "1")
            .unwrap_or(false)
        && std::path::Path::new(crate::debian_trixie::DEBIAN_ROOTFS_OUT).exists()
    {
        args.push("-drive".into());
        args.push(format!(
            "file={},if=none,id=deb0,format=raw,readonly=on",
            crate::debian_trixie::DEBIAN_ROOTFS_OUT
        ));
        args.push("-device".into());
        args.push("virtio-blk-pci,drive=deb0,disable-modern=on".into());
    }
    // Host audio output for interactive runs (cards 33.2 / 42.2): probe `pa`, `pipewire`, `sdl`,
    // `alsa` and fall back to `none` only when no audio daemon is reachable.
    let audio_driver = detect_audio_backend();
    args.push("-audiodev".into());
    args.push(audio_device_arg(audio_driver));
    args.push("-device".into());
    args.push("AC97,audiodev=snd0".into());
    if opts.vnc {
        args.push("-vnc".into());
        args.push(":0".into());
    } else {
        args.push("-display".into());
        args.push("gtk,gl=off".into());
    }
    if opts.kvm {
        args.extend(["-accel", "kvm", "-cpu", "host"].map(String::from));
    }
    args
}

fn live_gui_auto_cmd(opts: &LiveGuiOpts) -> String {
    let mode_flag = if opts.gui { "--gui" } else { "--tabs" };
    format!(
        "vm-alpine-desktop {mode_flag} --font-scale {}",
        opts.font_scale
    )
}

/// `cargo xtask live-gui [--gtk | --vnc] [--gui] [--font-scale 1|2] [--no-persist] [--no-kvm] [--build] [--dry-run]`:
/// launch the interactive tabbed Alpine Linux desktop (`--tabs` by default, or `--gui` for the
/// 256 MiB Xorg/Openbox `[GUI]` + air-gapped `[VAULT]` workstation) with SLIRP uplink and NVMe.
pub fn run_live_gui(args: &[String]) -> i32 {
    let opts = match parse_live_gui_args(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if opts.help {
        println!(
            "usage: cargo xtask live-gui [--gtk | --vnc] [--gui] [--font-scale 1|2] [--no-persist] [--no-kvm] [--build] [--dry-run]"
        );
        return 0;
    }
    let _persist_flag = if opts.persist { " --persist" } else { "" };
    let cmd_line = live_gui_auto_cmd(&opts);
    if opts.dry_run {
        let qargs = live_gui_qemu_args(&opts, 0, "target/qemu-test/livegui-persist.img");
        println!("qemu-system-x86_64 {}", qargs.join(" "));
        println!("auto-cmd: {cmd_line}");
        return 0;
    }
    let _ = crate::alpine_gui::ensure_gui_rootfs();
    let iso_path = std::path::Path::new("target/hvos.iso");
    let gui_rootfs_newer = match (
        fs::metadata(crate::alpine_gui::GUI_ROOTFS_OUT).and_then(|m| m.modified()),
        fs::metadata(iso_path).and_then(|m| m.modified()),
    ) {
        (Ok(gui_mtime), Ok(iso_mtime)) => gui_mtime > iso_mtime,
        _ => false,
    };
    if opts.build || !iso_path.exists() || gui_rootfs_newer {
        let iso_code = crate::iso::run(&["--dom0-shell".to_string()]);
        if iso_code != 0 {
            return iso_code;
        }
    }
    let log_dir = "target/qemu-test";
    if let Err(e) = fs::create_dir_all(log_dir) {
        eprintln!("failed to create {log_dir}: {e}");
        return 1;
    }
    let persist_path = format!("{log_dir}/livegui-persist.img");
    if let Err(e) = create_persist_image_sized(&persist_path, LIVE_GUI_PERSIST_DISK_BYTES) {
        eprintln!("failed to create {persist_path}: {e}");
        return 1;
    }
    let _responder = match HttpResponder::start() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("failed to start HttpResponder: {e}");
            return 1;
        }
    };
    let qargs = live_gui_qemu_args(&opts, _responder.port, &persist_path);
    println!(
        "launching live-gui ({cmd_line}); Ctrl+Shift+Q / Ctrl+Alt+Q returns to dom0>, Ctrl-A X stops QEMU"
    );
    let mut child = match Command::new("qemu-system-x86_64")
        .args(&qargs)
        .stdin(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("failed to spawn qemu-system-x86_64: {e}");
            return 1;
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            let _ = stdin.write_all(format!("\r\r\r{cmd_line}\n").as_bytes());
            let _ = stdin.flush();
            let mut buf = [0u8; 256];
            let mut host_in = std::io::stdin();
            while let Ok(n) = host_in.read(&mut buf) {
                if n == 0 || stdin.write_all(&buf[..n]).is_err() {
                    break;
                }
                let _ = stdin.flush();
            }
        });
    }
    match child.wait() {
        Ok(s) if s.success() || s.code() == Some(33) => 0,
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error waiting for qemu: {e}");
            1
        }
    }
}

pub fn run(opts: &Opts) -> Result {
    let _ = crate::alpine_gui::ensure_gui_rootfs();
    let log_dir = "target/qemu-test";
    fs::create_dir_all(log_dir).expect("failed to create target/qemu-test");
    let log_path = format!("{log_dir}/{}.log", opts.name);
    let _ = fs::remove_file(&log_path); // delete old log first

    let in_path = opts.input.as_ref().map(|bytes| {
        let p = format!("{log_dir}/{}.in", opts.name);
        fs::write(&p, bytes).expect("failed to write scripted input file");
        p
    });
    let persist_path = run_persist_path(&opts.name);
    if let Err(e) = ensure_run_persist_image(&persist_path) {
        eprintln!(
            "failed to prepare {persist_path}: {e}\n\
             hint: `cargo xtask build-linux-guest` writes the pristine ext4 cow-slice.img / \
             home-slice.img that a [WORK] CoW domain binds"
        );
        std::process::exit(1);
    }
    let responder = HttpResponder::start().expect("failed to bind host HTTP responder");
    // The WireGuard-style `sys-vpn` tunnel terminator (card 43.2) echoes UDP datagrams on an
    // ephemeral loopback port for deterministic gate testing; it lives alongside the TCP
    // responders. (A SLIRP `hostfwd=udp` rule is intentionally NOT added to the `-netdev`
    // string: QEMU would bind the host endpoint itself and collide with the terminator's
    // socket. The gate exercises tunnel framing deterministically within `dom0` instead.)
    let udp_tunnel =
        UdpTunnelTerminator::start().expect("failed to bind host UDP tunnel terminator");
    // Small delay to ensure the HTTP/UDP responder threads are ready before QEMU connects.
    std::thread::sleep(Duration::from_millis(100));
    let args = build_args(
        opts,
        &log_path,
        in_path.as_deref(),
        responder.ports,
        udp_tunnel.port,
        &persist_path,
    );

    eprintln!("QEMU command: qemu-system-x86_64 {}", args.join(" "));
    let mut child: Child = Command::new("qemu-system-x86_64")
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn qemu-system-x86_64");

    let deadline = Instant::now() + Duration::from_secs(opts.timeout_secs);
    let mut timed_out = false;
    let mut iteration = 0;

    loop {
        iteration += 1;
        // 1. Did the child exit?
        match child.try_wait() {
            Ok(Some(status)) => {
                eprintln!(
                    "QEMU exited with status: {:?}, iteration: {}",
                    status, iteration
                );
                break;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("error waiting for qemu: {e}");
                break;
            }
        }

        // 2. Did we run out of time?
        if Instant::now() >= deadline {
            timed_out = true;
            eprintln!("QEMU timed out after {} iterations", iteration);
            break;
        }

        // 3. Poll the log and check the verdict.
        let log = read_log(&log_path);
        if iteration % 50 == 0 {
            eprintln!("Iteration {}, log len: {}", iteration, log.len());
        }
        let v = verdict::check(&log, &opts.expects, &opts.nots);
        if v.ok {
            // Success: kill the child and return pass.
            let _ = child.kill();
            let _ = child.wait();
            return Result {
                ok: true,
                missing: Vec::new(),
                forbidden: Vec::new(),
                log_path,
            };
        }

        std::thread::sleep(Duration::from_millis(100));
    }

    // Child exited OR timeout. Do a final check, then always kill + wait.
    let log = read_log(&log_path);
    let v = verdict::check(&log, &opts.expects, &opts.nots);
    let _ = child.kill();
    let _ = child.wait();

    Result {
        ok: v.ok && !timed_out,
        missing: v.missing,
        forbidden: v.forbidden,
        log_path,
    }
}

/// Run QEMU with OVMF UEFI firmware on Q35 machine type.
/// This is used for the UEFI boot test (gate-35.3).
pub fn run_uefi_q35(
    image: &str,
    expects: &[String],
    nots: &[String],
    timeout_secs: u64,
    name: &str,
    input: Option<Vec<u8>>,
    extra_args: &[String],
) -> Result {
    let _ = crate::alpine_gui::ensure_gui_rootfs();
    let log_dir = "target/qemu-test";
    fs::create_dir_all(log_dir).expect("failed to create target/qemu-test");
    let log_path = format!("{log_dir}/{name}.log");
    let _ = fs::remove_file(&log_path); // delete old log first

    let in_path = input.as_ref().map(|bytes| {
        let p = format!("{log_dir}/{name}.in");
        fs::write(&p, bytes).expect("failed to write scripted input file");
        p
    });
    let persist_path = format!("{log_dir}/{name}-persist.img");
    // Fixed per-run name (gate scripts pass `--name p413-...`), so recreate: the slices must be
    // pristine on every gate run, not the previous run's upperdir.
    create_persist_image(&persist_path).expect("failed to create persistence disk image");
    let responder = HttpResponder::start().expect("failed to bind host HTTP responder");

    // Find OVMF firmware
    let ovmf_code = find_ovmf_code().expect("OVMF firmware not found");

    let mut args: Vec<String> = vec![
        "-display".into(),
        "none".into(),
        "-no-reboot".into(),
        "-rtc".into(),
        "base=utc".into(),
        "-M".into(),
        "q35".into(),
        "-m".into(),
        "2048M".into(),
        "-smp".into(),
        "4".into(),
        "-drive".into(),
        format!("if=pflash,format=raw,readonly=on,file={ovmf_code}"),
        "-drive".into(),
        format!("format=raw,file={image}"),
    ];

    // Serial
    match in_path {
        Some(inp) => {
            args.push("-chardev".into());
            args.push(format!("file,id=ser0,path={log_path},input-path={inp}"));
            args.push("-serial".into());
            args.push("chardev:ser0".into());
        }
        None => {
            args.push("-serial".into());
            args.push(format!("file:{log_path}"));
        }
    }

    args.push("-device".into());
    args.push("isa-debug-exit,iobase=0xf4,iosize=0x04".into());

    // Host uplink NIC (SLIRP with guestfwd for HTTP/APK)
    args.push("-netdev".into());
    args.push(format!(
        "user,id=net0,guestfwd=tcp:{GUESTFWD_ADDR}:80-tcp:127.0.0.1:{}",
        responder.port
    ));
    args.push("-device".into());
    args.push("virtio-net-pci,netdev=net0,disable-modern=on".into());

    // Host persistence disk (virtio-blk)
    args.push("-drive".into());
    args.push(format!(
        "file={persist_path},if=none,id=persist0,format=raw"
    ));
    args.push("-device".into());
    args.push("virtio-blk-pci,drive=persist0,disable-modern=on".into());

    // GUI rootfs disk (read-only virtio-blk)
    if let Some(rootfs) = gui_rootfs_image() {
        args.push("-drive".into());
        args.push(format!(
            "file={rootfs},if=none,id=gui0,format=raw,readonly=on"
        ));
        args.push("-device".into());
        args.push("virtio-blk-pci,drive=gui0,disable-modern=on".into());
    }
    // Optional second read-only template disk (`deb0`) so an `HVOS_GUI_TEMPLATE=xfce` integration
    // session (card 45.4) can also boot `debian-13` AppVMs when `HVOS_ATTACH_DEBIAN=1` is set.
    if gui_template_is_xfce()
        && std::env::var("HVOS_ATTACH_DEBIAN")
            .map(|v| v == "1")
            .unwrap_or(false)
        && std::path::Path::new(crate::debian_trixie::DEBIAN_ROOTFS_OUT).exists()
    {
        args.push("-drive".into());
        args.push(format!(
            "file={},if=none,id=deb0,format=raw,readonly=on",
            crate::debian_trixie::DEBIAN_ROOTFS_OUT
        ));
        args.push("-device".into());
        args.push("virtio-blk-pci,drive=deb0,disable-modern=on".into());
    }

    // Audio (interactive runs probe a host backend, headless UEFI gates stay on `none`)
    args.push("-audiodev".into());
    args.push(if extra_args.iter().any(|a| a == "-display") {
        audio_device_arg(detect_audio_backend())
    } else {
        "none,id=snd0".to_string()
    });
    args.push("-device".into());
    args.push("AC97,audiodev=snd0".into());

    // KVM acceleration
    args.push("-accel".into());
    args.push("kvm".into());
    args.push("-cpu".into());
    args.push("host".into());

    // Extra user-provided args
    args.extend(extra_args.iter().cloned());

    let mut child = Command::new("qemu-system-x86_64")
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to spawn qemu-system-x86_64");

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut timed_out = false;

    loop {
        // 1. Did the child exit?
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {}
            Err(e) => {
                eprintln!("error waiting for qemu: {e}");
                break;
            }
        }

        // 2. Did we run out of time?
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }

        // 3. Poll the log and check the verdict.
        let log = read_log(&log_path);
        let v = verdict::check(&log, expects, nots);
        if v.ok {
            // Success: kill the child and return pass.
            let _ = child.kill();
            let _ = child.wait();
            return Result {
                ok: true,
                missing: Vec::new(),
                forbidden: Vec::new(),
                log_path,
            };
        }

        std::thread::sleep(Duration::from_millis(100));
    }

    // Child exited OR timeout. Do a final check, then always kill + wait.
    let log = read_log(&log_path);
    let v = verdict::check(&log, expects, nots);
    let _ = child.kill();
    let _ = child.wait();

    Result {
        ok: v.ok && !timed_out,
        missing: v.missing,
        forbidden: v.forbidden,
        log_path,
    }
}

#[cfg(test)]
mod tests {
    use super::decode_input;

    /// Write `magic` at the ext4 superblock `s_magic` offset of slice `lba` in `path`.
    fn set_magic(path: &std::path::Path, lba: u64, magic: [u8; 2]) {
        use std::io::{Seek, SeekFrom};
        let mut f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.seek(SeekFrom::Start(lba * 512 + super::EXT4_MAGIC_OFFSET))
            .unwrap();
        use std::io::Write;
        f.write_all(&magic).unwrap();
    }

    fn slice(lba: u64, sectors: u64, path: &std::path::Path) -> Vec<u8> {
        let bytes = std::fs::read(path).unwrap();
        let start = (lba * 512) as usize;
        bytes[start..start + (sectors * 512) as usize].to_vec()
    }

    #[test]
    fn persist_image_is_zeroed_32_mib_and_retruncated() {
        let p = std::env::temp_dir().join(format!("hvos-persist-{}.img", std::process::id()));
        let path = p.to_str().unwrap();
        super::create_persist_image(path).unwrap();
        std::fs::write(&p, b"dirty").unwrap();
        super::create_persist_image(path).unwrap();
        let bytes = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!(bytes.len() as u64, super::PERSIST_DISK_BYTES);
        // Card 41.1: the CoW/home slice images are spliced in at LBAs >= 43000, so only the
        // region below the first slice (and the dirty marker just rewritten) must be zero.
        assert!(bytes[..43_000 * 512].iter().all(|&b| b == 0));
    }

    #[test]
    fn persist_image_splices_pristine_slices_at_43000_and_47096() {
        let cow = std::path::Path::new("target/linux-guest/cow-slice.img");
        let home = std::path::Path::new("target/linux-guest/home-slice.img");
        if !cow.is_file() || !home.is_file() {
            eprintln!("skipping: run `cargo xtask build-linux-guest` to build the slice images");
            return;
        }
        let p = std::env::temp_dir().join(format!("hvos-splice-{}.img", std::process::id()));
        let path = p.to_str().unwrap();
        super::create_persist_image(path).unwrap();
        let bytes = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);

        let cow_img = std::fs::read(cow).unwrap();
        let home_img = std::fs::read(home).unwrap();
        let c = 43_000 * 512;
        let h = 47_096 * 512;
        assert_eq!(&bytes[c..c + cow_img.len()], &cow_img[..]);
        assert_eq!(&bytes[h..h + home_img.len()], &home_img[..]);
        // ext4 magic relative to each slice start (byte 1024 + 56).
        assert_eq!(&bytes[c + 1_080..c + 1_082], &super::EXT4_MAGIC);
        assert_eq!(&bytes[h + 1_080..h + 1_082], &super::EXT4_MAGIC);
        // Everything between the slices and after `/home` stays zero.
        assert!(bytes[c + cow_img.len()..h].iter().all(|&b| b == 0));
        assert!(bytes[h + home_img.len()..].iter().all(|&b| b == 0));
    }

    #[test]
    fn run_persist_image_is_created_with_slices() {
        let p = std::env::temp_dir().join(format!("hvos-run-create-{}.img", std::process::id()));
        let path = p.to_str().unwrap();
        let _ = std::fs::remove_file(&p);
        let r = super::ensure_run_persist_image(path);
        let cow = std::path::Path::new("target/linux-guest/cow-slice.img");
        let home = std::path::Path::new("target/linux-guest/home-slice.img");
        let have_slices = cow.is_file() && home.is_file();
        if have_slices {
            r.unwrap();
            let bytes = std::fs::read(&p).unwrap();
            assert_eq!(bytes.len() as u64, super::PERSIST_DISK_BYTES);
            assert_eq!(slice(43_000, 4_096, &p), std::fs::read(cow).unwrap());
            assert_eq!(slice(47_096, 8_192, &p), std::fs::read(home).unwrap());
        } else {
            // Without the pristine images the run path must fail loudly, not boot a guest that
            // dies with HVOS_COW_UPPER_FAIL.
            let e = r.unwrap_err().to_string();
            assert!(e.contains("no ext4 superblock"), "unexpected error: {e}");
            // The disk itself is still there (sized), just uninitialised.
            assert_eq!(
                std::fs::metadata(&p).unwrap().len(),
                super::PERSIST_DISK_BYTES
            );
        }
        let _ = std::fs::remove_file(&p);
    }

    /// A reused image whose slices hold a filesystem keeps the guest's writes, but an
    /// uninitialised (zero) slice is re-spliced without touching the snapshot/PKGCACHE regions.
    #[test]
    fn run_persist_image_repairs_only_uninitialised_slices() {
        if !std::path::Path::new("target/linux-guest/cow-slice.img").is_file()
            || !std::path::Path::new("target/linux-guest/home-slice.img").is_file()
        {
            eprintln!("skipping: run `cargo xtask build-linux-guest` to build the slice images");
            return;
        }
        let p = std::env::temp_dir().join(format!("hvos-run-reuse-{}.img", std::process::id()));
        let path = p.to_str().unwrap();
        super::create_persist_image(path).unwrap();

        // Stamp the snapshot region, PKGCACHE, and a guest write inside the CoW slice.
        let mut bytes = std::fs::read(&p).unwrap();
        bytes[0..11].copy_from_slice(b"HVOSNAPST01");
        bytes[40_000 * 512] = 0xAB;
        let cow_start = 43_000 * 512;
        bytes[cow_start + 500_000] = 0x11;
        std::fs::write(&p, &bytes).unwrap();

        // Corrupt the /home superblock so the ext4 check must catch it.
        set_magic(&p, 47_096, [0, 0]);

        super::ensure_run_persist_image(path).unwrap();
        let home_after = slice(47_096, 8_192, std::path::Path::new(path)).to_vec();
        let after = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);

        // Snapshot + PKGCACHE + the CoW slice's own write survive.
        assert_eq!(&after[0..11], b"HVOSNAPST01");
        assert_eq!(after[40_000 * 512], 0xAB);
        assert_eq!(after[cow_start + 500_000], 0x11);
        // /home was re-spliced back to the pristine image.
        assert_eq!(
            home_after,
            std::fs::read("target/linux-guest/home-slice.img").unwrap()
        );
    }

    #[test]
    fn decodes_known_escapes() {
        assert_eq!(decode_input("\\r\\r\\rhi\\n").unwrap(), b"\r\r\rhi\n");
        assert_eq!(decode_input("a\\\\b").unwrap(), b"a\\b");
        assert_eq!(decode_input("plain").unwrap(), b"plain");
    }

    #[test]
    fn uplink_nic_args_present_without_host_ports() {
        let opts = super::Opts {
            image: "x.iso".into(),
            expects: Vec::new(),
            nots: Vec::new(),
            timeout_secs: 1,
            kvm: false,
            extra: Vec::new(),
            name: "t".into(),
            input: None,
        };
        let args = super::build_args(
            &opts,
            "t.log",
            None,
            [4242, 4243, 4244, 4245],
            51821,
            "t-persist.img",
        )
        .join(" ");
        assert!(args.contains(
            "-netdev user,id=net0,guestfwd=tcp:10.0.2.100:80-tcp:127.0.0.1:4242 -device virtio-net-pci,netdev=net0,disable-modern=on"
        ));
        assert!(!args.contains("hostfwd"));
        assert!(args.contains(
            "-drive file=t-persist.img,if=none,id=persist0,format=raw -device virtio-blk-pci,drive=persist0,disable-modern=on"
        ));
    }

    #[test]
    fn udp_tunnel_terminator_echoes_and_counts() {
        use std::net::UdpSocket;
        let t = super::UdpTunnelTerminator::start().unwrap();
        let port = t.port;
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        sock.send_to(b"wg-handshake", ("127.0.0.1", port)).unwrap();
        let mut buf = [0u8; 32];
        let (n, _) = sock.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"wg-handshake");
        assert_eq!(t.received(), 1);
    }

    #[test]
    fn udp_tunnel_terminator_verifies_wg_aead_and_replay() {
        use super::{vpn, wg};
        use std::net::UdpSocket;
        let t = super::UdpTunnelTerminator::start().unwrap();
        let port = t.port;
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(std::time::Duration::from_millis(300)))
            .unwrap();

        // 1. Parse standard `.conf` profile and execute real Noise_IKpsk2 handshake.
        let mut conf_buf = [0u8; 512];
        let conf_str = wg::format_local_slirp_conf([127, 0, 0, 1], port, &mut conf_buf).unwrap();
        let cfg = wg::parse_wg_conf(conf_str).unwrap();
        let mut client = wg::WgPeerSession::new();
        client.load_config(cfg);

        let mut init_msg = [0u8; wg::WG_HANDSHAKE_INIT_LEN];
        client
            .initiate_handshake(1_770_000_000, 1, [0x2au8; 32], &mut init_msg)
            .unwrap();
        sock.send_to(&init_msg, ("127.0.0.1", port)).unwrap();
        let mut rx = [0u8; wg::WG_MAX_TRANSPORT_PKT];
        let (rn, _) = sock.recv_from(&mut rx).unwrap();
        assert_eq!(rn, wg::WG_HANDSHAKE_RESP_LEN);
        client
            .handle_handshake_response(&rx[..rn], 1_770_000_000)
            .unwrap();
        assert!(client.is_established());
        assert_eq!(t.wg_handshakes(), 1);

        // Build an inner Ethernet+IPv4+UDP probe frame and encrypt via real WireGuard session.
        let inner_ep = vpn::VpnPeerEndpoint {
            local_mac: [0x52, 0x54, 0x00, 0x12, 0x34, 0x02],
            peer_mac: [0x52, 0x55, 0xcb, 0x00, 0x71, 0x02],
            local_ip: [203, 0, 113, 15],
            peer_ip: [203, 0, 113, 10],
            local_port: 44444,
            peer_port: vpn::WG_DEFAULT_PORT,
            key: [0u8; 32],
        };
        let mut inner_eth = [0u8; 128];
        let inner_len = vpn::wrap_wg_udp_frame(&inner_ep, b"HVOS_WG_PING", &mut inner_eth).unwrap();
        let mut wg_pkt = [0u8; wg::WG_MAX_TRANSPORT_PKT];
        let wg_len = client
            .encap_eth_ipv4(
                &inner_eth[..inner_len],
                [203, 0, 113, 15],
                1_770_000_001,
                &mut wg_pkt,
            )
            .unwrap();

        // 2. Tampered datagram must be rejected silently.
        let mut bad = wg_pkt;
        bad[wg::WG_TRANSPORT_HDR_LEN + 2] ^= 0x40;
        sock.send_to(&bad[..wg_len], ("127.0.0.1", port)).unwrap();
        assert!(sock.recv_from(&mut rx).is_err());
        assert_eq!(t.wg_rejected(), 1);

        // 3. Valid authenticated datagram returns a sealed Type 4 reply carrying HVOS_WG_PEER_OK.
        sock.send_to(&wg_pkt[..wg_len], ("127.0.0.1", port))
            .unwrap();
        let (n, _) = sock.recv_from(&mut rx).unwrap();
        let mut dec = [0u8; wg::WG_MAX_INNER_IPV4];
        let dec_len = client
            .decrypt_ipv4(&rx[..n], 1_770_000_001, &mut dec)
            .unwrap();
        let reply_str =
            std::str::from_utf8(&dec[vpn::WG_IP_HLEN + vpn::WG_UDP_HLEN..dec_len]).unwrap();
        assert!(reply_str.contains("HVOS_WG_PEER_OK seq=1"));
        assert_eq!(t.wg_decapped(), 1);

        // 4. Replaying counter=0 must be dropped silently.
        sock.send_to(&wg_pkt[..wg_len], ("127.0.0.1", port))
            .unwrap();
        assert!(sock.recv_from(&mut rx).is_err());
        assert_eq!(t.wg_replayed(), 1);
    }

    #[test]
    fn responder_serves_sequential_and_concurrent_connections() {
        use std::io::{Read, Write};
        let r = super::HttpResponder::start().unwrap();
        let port = r.port;
        let fetch = move || {
            let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            c.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
            let mut got = Vec::new();
            c.read_to_end(&mut got).unwrap();
            got
        };
        for _ in 0..3 {
            assert_eq!(fetch(), super::HOST_HTTP_RESPONSE);
        }
        let hs: Vec<_> = (0..4).map(|_| std::thread::spawn(fetch)).collect();
        for h in hs {
            assert_eq!(h.join().unwrap(), super::HOST_HTTP_RESPONSE);
        }
    }

    #[test]
    fn responder_serves_apk_repo_endpoints() {
        use std::io::{Read, Write};
        let r = super::HttpResponder::start().unwrap();
        let port = r.port;
        let fetch = |path: &str| {
            let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let req = format!("GET {path} HTTP/1.0\r\nHost: 10.0.2.100\r\n\r\n");
            c.write_all(req.as_bytes()).unwrap();
            let mut got = Vec::new();
            c.read_to_end(&mut got).unwrap();
            let split = got
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .expect("HTTP response missing header separator");
            let head = std::str::from_utf8(&got[..split]).unwrap().to_string();
            let body = got[split + 4..].to_vec();
            (head, body)
        };
        let (idx_head, idx_body) = fetch(super::APK_INDEX_PATH);
        assert!(idx_head.starts_with("HTTP/1.0 200 OK"), "{idx_head}");
        assert_eq!(idx_body, super::apkindex_bytes());

        let (pkg_head, pkg_body) = fetch(super::APK_PKG_PATH);
        assert!(pkg_head.starts_with("HTTP/1.0 200 OK"), "{pkg_head}");
        assert_eq!(pkg_body, super::hvos_hello_apk());
    }

    #[test]
    fn responder_serves_hvpkg_endpoints() {
        use std::io::{Read, Write};
        let r = super::HttpResponder::start().unwrap();
        let port = r.port;
        let fetch = |path: &str| {
            let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let req = format!("GET {path} HTTP/1.0\r\nHost: 10.0.2.100\r\n\r\n");
            c.write_all(req.as_bytes()).unwrap();
            let mut got = Vec::new();
            c.read_to_end(&mut got).unwrap();
            let split = got
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .expect("HTTP response missing header separator");
            let head = std::str::from_utf8(&got[..split]).unwrap().to_string();
            let body = got[split + 4..].to_vec();
            (head, body)
        };

        // /pkg/index returns the deterministic catalog.
        let (idx_head, idx_body) = fetch(super::HVPKG_INDEX_PATH);
        assert!(idx_head.starts_with("HTTP/1.0 200 OK"), "{idx_head}");
        let idx = std::str::from_utf8(&idx_body).unwrap();
        for name in ["hvpkg-hello", "hvpkg-diag", "hvpkg-broken"] {
            assert!(
                idx.contains(&format!("{name} 1.0.0 zones=")),
                "missing {name}: {idx}"
            );
        }
        // Card 40.2: the four daily-driver bundles appear in the live index.
        for (name, ver) in [
            ("htop", "3.3.0-r0"),
            ("curl", "8.14.1-r3"),
            ("nano", "8.2-r0"),
            ("tmux", "3.5a-r0"),
        ] {
            assert!(
                idx.contains(&format!("{name} {ver} zones=WORK|DISP sha256=")),
                "missing daily-driver {name}: {idx}"
            );
        }

        // /pkg/hvpkg-hello-1.0.0.hvpkg returns header (magic) + payload.
        let (hello_head, hello_body) = fetch("/pkg/hvpkg-hello-1.0.0.hvpkg");
        assert!(hello_head.starts_with("HTTP/1.0 200 OK"), "{hello_head}");
        assert_eq!(&hello_body[..8], b"HVPKG01\0");
        assert_eq!(hello_body.len(), 104 + b"HVOS_HVPKG_HELLO_PAYLOAD_v1".len());

        // /pkg/hvpkg-broken-1.0.0.hvpkg is served (valid magic) but its digest is tampered; the
        // consumer (dom0 hvpkg) rejects it by the manifest SHA-256 before touching any domain.
        let (broken_head, broken_body) = fetch("/pkg/hvpkg-broken-1.0.0.hvpkg");
        assert!(broken_head.starts_with("HTTP/1.0 200 OK"), "{broken_head}");
        assert_eq!(&broken_body[..8], b"HVPKG01\0");
        assert_eq!(
            broken_body.len(),
            104 + b"HVOS_HVPKG_BROKEN_PAYLOAD_v1".len()
        );

        // Card 40.2: each daily-driver `/pkg/<name>-<ver>.hvpkg` endpoint serves a valid HVPKG01
        // bundle whose digest matches its payload.
        for (name, ver) in [
            ("htop", "3.3.0-r0"),
            ("curl", "8.14.1-r3"),
            ("nano", "8.2-r0"),
            ("tmux", "3.5a-r0"),
        ] {
            let (dd_head, dd_body) = fetch(&format!("/pkg/{name}-{ver}.hvpkg"));
            assert!(dd_head.starts_with("HTTP/1.0 200 OK"), "{name}: {dd_head}");
            assert_eq!(&dd_body[..8], b"HVPKG01\0", "{name}: bad magic");
            let plen = u32::from_le_bytes(dd_body[20..24].try_into().unwrap()) as usize;
            assert_eq!(dd_body.len(), 104 + plen, "{name}: length mismatch");
            // SHA-256 (openssl) over the payload must match the header digest.
            let digest = dd_body[72..104].to_vec();
            let actual = super::openssl_dgst_binary("-sha256", &dd_body[104..]);
            assert_eq!(digest, actual, "{name}: digest mismatch");
        }
    }

    #[test]
    fn rejects_unknown_or_trailing_escape() {
        assert!(decode_input("\\t").is_err());
        assert!(decode_input("abc\\").is_err());
    }

    #[test]
    fn live_gui_parses_defaults_and_flags() {
        let def = super::parse_live_gui_args(&[]).unwrap();
        assert!(!def.vnc);
        assert!(!def.gui);
        assert_eq!(def.font_scale, 1);
        assert!(def.persist);
        assert!(!def.dry_run);
        assert_eq!(
            super::live_gui_auto_cmd(&def),
            "vm-alpine-desktop --tabs --font-scale 1"
        );
        let qargs = super::live_gui_qemu_args(&def, 12345, "target/qemu-test/livegui-persist.img");
        assert!(qargs.windows(2).any(|w| w == ["-m", "4096M"]));
        assert_eq!(super::LIVE_GUI_PERSIST_DISK_BYTES, 2048 * 1024 * 1024);

        let vnc = super::parse_live_gui_args(&[
            "--vnc".into(),
            "--gui".into(),
            "--font-scale".into(),
            "2".into(),
            "--no-persist".into(),
            "--no-kvm".into(),
            "--dry-run".into(),
        ])
        .unwrap();
        assert!(vnc.vnc);
        assert!(vnc.gui);
        assert_eq!(vnc.font_scale, 2);
        assert!(!vnc.persist);
        assert!(!vnc.kvm);
        assert!(vnc.dry_run);
        assert_eq!(
            super::live_gui_auto_cmd(&vnc),
            "vm-alpine-desktop --gui --font-scale 2"
        );

        assert!(super::parse_live_gui_args(&["--font-scale".into(), "3".into()]).is_err());
        assert!(super::parse_live_gui_args(&["--bogus".into()]).is_err());
    }

    #[test]
    fn every_dom0_command_is_documented_in_usage_md() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest_dir.parent().unwrap();
        let shell_rs = std::fs::read_to_string(root.join("crates/dom0-rt/src/shell.rs")).unwrap();
        let usage_md = std::fs::read_to_string(root.join("docs/USAGE.md")).unwrap();

        let start = shell_rs.find("const COMMANDS: &[CmdSpec] = &[").unwrap();
        let end = shell_rs[start..].find("];").unwrap() + start;
        let block = &shell_rs[start..end];

        let mut count = 0usize;
        for line in block.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("name: \"") {
                if let Some(cmd) = rest.strip_suffix("\",") {
                    count += 1;
                    let needle = format!("`{cmd}");
                    assert!(
                        usage_md.contains(&needle),
                        "dom0 command `{cmd}` missing from docs/USAGE.md"
                    );
                }
            }
        }
        assert!(count >= 50, "expected at least 50 commands, found {count}");
    }
}
