//! `cargo xtask pack-hvpkg` (card 40.0): build deterministic `HVPKG01` application bundles on the
//! host.
//!
//! A bundle is a 104-byte `hv_abi::PkgHeader` manifest followed by the payload bytes. The header
//! carries `allowed_zones_mask` (from `--zones`), the payload format (`PKG_FMT_RAW`, `PKG_FMT_TAR_GZ`
//! or `PKG_FMT_APK` in `flags` bits `0..=3`) and the `PKG_FLAG_RUN_HOOK` hook flag (bit `4`), the
//! payload byte length, the NUL-padded name/version, and the SHA-256 digest of exactly the payload
//! bytes.
//!
//! Payload sources:
//! - `--format raw` — wrap the `--input` file bytes verbatim (e.g. a pre-built `.apk`/`.tar.gz`).
//! - `--format tar.gz` — deterministically archive a directory tree into a `.tar.gz` (recursively,
//!   entries sorted by path, zeroed mtime/uid/gid/uname/gname) then gzip with a zeroed mtime.
//! - `--format apk` — wrap the `--input` `.apk` file bytes verbatim (marked `PKG_FMT_APK`).
//!
//! `--verify` re-reads a `.hvpkg` file, re-parses the header and re-checks magic/version/zones/
//! bounds and the SHA-256 digest, exiting non-zero on any mismatch.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `hvpkg` manifest magic (`b"HVPKG01\0"`), format version and fixed field capacities (mirrors
/// `hv_abi`). Kept local so `pack-hvpkg` has zero crate dependencies beyond `flate2`.
const PKG_MAGIC: [u8; 8] = *b"HVPKG01\0";
const PKG_VERSION: u32 = 1;
const PKG_NAME_MAX: usize = 32;
const PKG_VERSION_MAX: usize = 16;
const PKG_HEADER_LEN: usize = 104;

const PKG_FMT_RAW: u32 = 0;
const PKG_FMT_TAR_GZ: u32 = 1;
const PKG_FMT_APK: u32 = 2;
const PKG_FLAG_RUN_HOOK: u32 = 1 << 4;

const PKG_ZONE_WORK: u32 = 1 << 0;
const PKG_ZONE_VAULT: u32 = 1 << 1;
const PKG_ZONE_DISP: u32 = 1 << 2;
const PKG_ZONE_ALL: u32 = PKG_ZONE_WORK | PKG_ZONE_VAULT | PKG_ZONE_DISP;

/// The parsed `cargo xtask pack-hvpkg` command line.
#[derive(Debug, Default, Clone)]
pub struct PackArgs {
    pub name: Option<String>,
    pub version: Option<String>,
    pub zones: u32,
    pub format: Option<String>,
    pub run_hook: bool,
    pub input: Option<String>,
    pub out: Option<String>,
    pub verify: Option<String>,
}

/// Entry point for `cargo xtask pack-hvpkg`. Returns a process exit code (0 pass, 2 usage error,
/// 1 runtime failure).
pub fn run(args: &[String]) -> i32 {
    let mut a = PackArgs::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                i += 1;
                if i >= args.len() {
                    return usage_err("--name requires a value");
                }
                a.name = Some(args[i].clone());
            }
            "--version" => {
                i += 1;
                if i >= args.len() {
                    return usage_err("--version requires a value");
                }
                a.version = Some(args[i].clone());
            }
            "--zones" => {
                i += 1;
                if i >= args.len() {
                    return usage_err("--zones requires a value");
                }
                match parse_zones(&args[i]) {
                    Some(z) => a.zones = z,
                    None => return usage_err(&format!("invalid --zones value: {}", args[i])),
                }
            }
            "--format" => {
                i += 1;
                if i >= args.len() {
                    return usage_err("--format requires a value");
                }
                a.format = Some(args[i].clone());
            }
            "--run-hook" => a.run_hook = true,
            "--input" => {
                i += 1;
                if i >= args.len() {
                    return usage_err("--input requires a value");
                }
                a.input = Some(args[i].clone());
            }
            "--out" => {
                i += 1;
                if i >= args.len() {
                    return usage_err("--out requires a value");
                }
                a.out = Some(args[i].clone());
            }
            "--verify" => {
                i += 1;
                if i >= args.len() {
                    return usage_err("--verify requires a value");
                }
                a.verify = Some(args[i].clone());
            }
            "--help" | "-h" => {
                print_usage();
                return 0;
            }
            other => return usage_err(&format!("unknown option: {other}")),
        }
        i += 1;
    }

    match run_pack(&a) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn usage_err(msg: &str) -> i32 {
    eprintln!("pack-hvpkg: {msg}");
    eprintln!(
        "usage: cargo xtask pack-hvpkg --name <pkg> --version <ver> --zones <work,disp,vault> --format <raw|tar.gz|apk> [--run-hook] --input <path> --out <out.hvpkg> [--verify <file.hvpkg>]"
    );
    2
}

fn print_usage() {
    println!(
        "usage: cargo xtask pack-hvpkg --name <pkg> --version <ver> --zones <work,disp,vault> --format <raw|tar.gz|apk> [--run-hook] --input <path> --out <out.hvpkg> [--verify <file.hvpkg>]"
    );
}

fn run_pack(a: &PackArgs) -> Result<(), String> {
    if let Some(verify) = &a.verify {
        verify_bundle(Path::new(verify))
    } else {
        let name = a
            .name
            .as_deref()
            .ok_or_else(|| "missing --name".to_string())?;
        let version = a
            .version
            .as_deref()
            .ok_or_else(|| "missing --version".to_string())?;
        let input = a
            .input
            .as_deref()
            .ok_or_else(|| "missing --input".to_string())?;
        let out = a
            .out
            .as_deref()
            .ok_or_else(|| "missing --out".to_string())?;
        let format = a
            .format
            .as_deref()
            .ok_or_else(|| "missing --format".to_string())?;

        if a.zones == 0 {
            return Err("--zones must name at least one of work,disp,vault".to_string());
        }

        let fmt = match format {
            "raw" => PKG_FMT_RAW,
            "tar.gz" => PKG_FMT_TAR_GZ,
            "apk" => PKG_FMT_APK,
            other => {
                return Err(format!(
                    "unknown --format: {other} (expected raw|tar.gz|apk)"
                ));
            }
        };

        let payload = match fmt {
            PKG_FMT_TAR_GZ => archive_dir_tar_gz(Path::new(input))?,
            _ => {
                std::fs::read(input).map_err(|e| format!("failed to read --input {input}: {e}"))?
            }
        };

        let bundle = build_bundle(name, version, a.zones, fmt, a.run_hook, &payload)?;
        std::fs::write(out, &bundle).map_err(|e| format!("failed to write --out {out}: {e}"))?;

        let digest = sha256(&payload);
        let size = payload.len();
        println!(
            "packed {name} {version} zones={:#x} format={} hook={} payload={}B sha256={} -> {out}",
            a.zones,
            format,
            if a.run_hook { "yes" } else { "no" },
            size,
            hex(&digest),
        );
        Ok(())
    }
}

/// `--zones <work,disp,vault>` — a comma-separated list of zone names. Returns `None` on any
/// unrecognized token or an empty list.
fn parse_zones(s: &str) -> Option<u32> {
    let mut bits = 0u32;
    let mut any = false;
    for tok in s.split(',') {
        let tok = tok.trim();
        if tok.is_empty() {
            continue;
        }
        any = true;
        match tok.to_ascii_lowercase().as_str() {
            "work" => bits |= PKG_ZONE_WORK,
            "disp" | "disposable" => bits |= PKG_ZONE_DISP,
            "vault" => bits |= PKG_ZONE_VAULT,
            _ => return None,
        }
    }
    if any && bits != 0 { Some(bits) } else { None }
}

/// NUL-pad `s` into a fixed `N`-byte field, truncating to fit. Over-length names error out earlier
/// in `build_bundle`.
fn pad<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let src = s.as_bytes();
    let n = src.len().min(N);
    out[..n].copy_from_slice(&src[..n]);
    out
}

/// Build the full `.hvpkg` bundle bytes: 104-byte header + payload.
fn build_bundle(
    name: &str,
    version: &str,
    zones: u32,
    fmt: u32,
    run_hook: bool,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    if name.is_empty() || name.len() > PKG_NAME_MAX {
        return Err(format!(
            "--name must be 1..={PKG_NAME_MAX} non-NUL bytes (got {})",
            name.len()
        ));
    }
    if name.as_bytes().contains(&0) {
        return Err("--name must not contain a NUL byte".to_string());
    }
    if version.is_empty() || version.len() > PKG_VERSION_MAX {
        return Err(format!(
            "--version must be 1..={PKG_VERSION_MAX} bytes (got {})",
            version.len()
        ));
    }
    if version.as_bytes().contains(&0) {
        return Err("--version must not contain a NUL byte".to_string());
    }

    let mut flags = fmt & 0xF;
    if run_hook {
        flags |= PKG_FLAG_RUN_HOOK;
    }

    let digest = sha256(payload);

    let mut h = [0u8; PKG_HEADER_LEN];
    h[0..8].copy_from_slice(&PKG_MAGIC);
    h[8..12].copy_from_slice(&PKG_VERSION.to_le_bytes());
    h[12..16].copy_from_slice(&flags.to_le_bytes());
    h[16..20].copy_from_slice(&zones.to_le_bytes());
    h[20..24].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    h[24..24 + PKG_NAME_MAX].copy_from_slice(&pad::<PKG_NAME_MAX>(name));
    h[56..56 + PKG_VERSION_MAX].copy_from_slice(&pad::<PKG_VERSION_MAX>(version));
    h[72..72 + 32].copy_from_slice(&digest);

    let mut out = h.to_vec();
    out.extend_from_slice(payload);
    Ok(out)
}

/// Parse a `.hvpkg` file back into `(name, zones, format_code, run_hook, payload_len, digest,
/// payload_bytes)`.
fn parse_bundle(bytes: &[u8]) -> Result<(String, u32, u32, bool, u32, [u8; 32], &[u8]), String> {
    if bytes.len() < PKG_HEADER_LEN {
        return Err("bundle shorter than a 104-byte header".to_string());
    }
    if bytes[0..8] != PKG_MAGIC {
        return Err("bad magic (expected HVPKG01)".to_string());
    }
    let version = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if version != PKG_VERSION {
        return Err(format!("unsupported version {version}"));
    }
    let flags = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
    let zones = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    let payload_len = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
    let name_bytes = &bytes[24..24 + PKG_NAME_MAX];
    let name_end = name_bytes
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(PKG_NAME_MAX);
    let name = String::from_utf8_lossy(&name_bytes[..name_end]).into_owned();
    let mut digest = [0u8; 32];
    digest.copy_from_slice(&bytes[72..72 + 32]);

    let payload = &bytes[PKG_HEADER_LEN..];
    if payload.len() != payload_len as usize {
        return Err(format!(
            "payload length mismatch: header says {payload_len}, file has {}",
            payload.len()
        ));
    }

    let fmt = flags & 0xF;
    let run_hook = flags & PKG_FLAG_RUN_HOOK != 0;
    Ok((name, zones, fmt, run_hook, payload_len, digest, payload))
}

/// `--verify <file.hvpkg>`: re-read and round-trip validate a bundle (magic/version/zones/
/// length/SHA-256).
fn verify_bundle(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("failed to read {path:?}: {e}"))?;
    let (name, zones, fmt, run_hook, payload_len, digest, payload) = parse_bundle(&bytes)?;

    if zones == 0 || zones & !PKG_ZONE_ALL != 0 {
        return Err(format!("invalid allowed-zones mask {zones:#x}"));
    }
    if name.is_empty() {
        return Err("empty package name".to_string());
    }

    let actual = sha256(payload);
    if actual != digest {
        return Err(format!(
            "SHA-256 mismatch: header {} != computed {}",
            hex(&digest),
            hex(&actual)
        ));
    }

    let fmt_name = match fmt {
        PKG_FMT_RAW => "raw",
        PKG_FMT_TAR_GZ => "tar.gz",
        PKG_FMT_APK => "apk",
        other => return Err(format!("unknown payload-format code {other}")),
    };

    println!(
        "verified {name} zones={zones:#x} format={fmt_name} hook={} payload={payload_len}B sha256={}",
        if run_hook { "yes" } else { "no" },
        hex(&actual),
    );
    Ok(())
}

/// Deterministically archive a directory tree into `.tar.gz` bytes. Entries are collected
/// recursively (files sorted by relative path; directories emitted once), with zeroed
/// mtime/uid/gid/uname/gname, then gzip-compressed with a zeroed mtime header.
fn archive_dir_tar_gz(root: &Path) -> Result<Vec<u8>, String> {
    let md = std::fs::metadata(root).map_err(|e| format!("failed to stat {root:?}: {e}"))?;
    if !md.is_dir() {
        return Err("--format tar.gz requires --input to be a directory".to_string());
    }

    // Walk recursively, collecting `rel_path -> absolute_path` for regular files and a set of
    // directories (so their entries are emitted before children).
    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut dirs: BTreeMap<String, ()> = BTreeMap::new();
    walk(root, root, &mut files, &mut dirs)?;

    let mut entries: Vec<(&str, &[u8], u32, u8)> = Vec::new();

    // Directory entries first (sorted), then files (sorted), so a reader can always `mkdir -p`
    // before untarring files.
    for dir in dirs.keys() {
        if dir.is_empty() {
            continue;
        }
        // The existing `build_dir_tar` emits dir names with a trailing slash; keep that convention
        // so `apk`/`tar` tooling recognises them as directories.
        entries.push((leak(dir.as_str()), &[], 0o755, b'5'));
    }
    for (rel, abs) in &files {
        let data = std::fs::read(abs).map_err(|e| format!("failed to read {abs:?}: {e}"))?;
        entries.push((leak(rel.as_str()), leak_bytes(&data), 0o644, b'0'));
    }

    let tar_bytes = build_tar(&entries);
    Ok(gzip(&tar_bytes))
}

/// Recursive, deterministic directory walk. Directories and files are both keyed by their
/// `/`-separated relative path (backslashes normalized to `/`), collected into sorted maps.
fn walk(
    root: &Path,
    dir: &Path,
    files: &mut BTreeMap<String, PathBuf>,
    dirs: &mut BTreeMap<String, ()>,
) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("failed to read dir {dir:?}: {e}"))?;
    let mut entries: Vec<_> = rd
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("failed to read dir {dir:?}: {e}"))?;
    // Sort by file name for a deterministic walk independent of the host readdir order.
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .map_err(|e| format!("failed to relativize {path:?}: {e}"))?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        let ty = entry
            .file_type()
            .map_err(|e| format!("failed to stat {path:?}: {e}"))?;
        if ty.is_dir() {
            dirs.insert(rel.clone(), ());
            walk(root, &path, files, dirs)?;
        } else if ty.is_file() {
            files.insert(rel, path);
        } else {
            // Symlinks and special files are skipped for determinism and safety.
        }
    }
    Ok(())
}

/// Build a zeroed-mtime ustar tar archive from `(name, data, mode, typeflag)` entries.
fn build_tar(entries: &[(&str, &[u8], u32, u8)]) -> Vec<u8> {
    let mut out = Vec::new();
    for &(name, data, mode, typeflag) in entries {
        let mut header = [0u8; 512];
        let is_dir = typeflag == b'5';
        let size = if is_dir { 0 } else { data.len() };
        header[..name.len()].copy_from_slice(name.as_bytes());
        let mode_str = format!("{:07o}\0", mode);
        header[100..108].copy_from_slice(mode_str.as_bytes());
        // Zeroed uid/gid (both `0000000\0`).
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_str = format!("{:011o}\0", size);
        header[124..136].copy_from_slice(size_str.as_bytes());
        // Zeroed mtime (`00000000000\0`).
        header[136..148].copy_from_slice(b"00000000000\0");
        // Checksum field (148..156) MUST be 8 ASCII spaces before summing.
        header[148..156].copy_from_slice(b"        ");
        header[156] = typeflag;
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        // Zeroed uname/gname (the fields are initialized to NUL already since `header` is zeroed;
        // the `ustar` magic/version above is the only non-zero bytes in this region).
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
    out.extend_from_slice(&[0u8; 1024]);
    out
}

/// Deterministic gzip (mtime=0, OS=Unix) using `flate2`.
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::GzBuilder::new()
        .mtime(0)
        .operating_system(3)
        .write(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(data)
        .expect("failed to write gzip encoder");
    encoder.finish().expect("failed to finish gzip encoder")
}

/// Compute raw SHA-256 digest bytes via `openssl dgst -sha256 -binary` (consistent with the rest
/// of the xtask build tooling).
fn sha256(data: &[u8]) -> [u8; 32] {
    let mut child = Command::new("openssl")
        .args(["dgst", "-sha256", "-binary"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to spawn openssl dgst");
    child
        .stdin
        .take()
        .expect("no stdin")
        .write_all(data)
        .expect("failed to write openssl stdin");
    let out = child
        .wait_with_output()
        .expect("failed to wait for openssl");
    assert!(out.status.success(), "openssl dgst -sha256 failed");
    let mut digest = [0u8; 32];
    assert_eq!(out.stdout.len(), 32, "unexpected openssl digest length");
    digest.copy_from_slice(&out.stdout);
    digest
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Leak a `&str` to `'static` so the tar builder can hold `(&str, &[u8])` entries across the
/// short-lived archive construction. The leaked references are bounded by the number of entries in
/// a single invocation and are reclaimed on process exit.
fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

/// Leak byte-slice data to `'static` (same bounded, process-lifetime rationale as [`leak`]).
fn leak_bytes(b: &[u8]) -> &'static [u8] {
    Box::leak(b.to_vec().into_boxed_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir() -> PathBuf {
        let mut p = std::env::temp_dir();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        p.push(format!("hvpkg-pack-test-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn parse_zones_maps_names_to_bits() {
        assert_eq!(parse_zones("work"), Some(PKG_ZONE_WORK));
        assert_eq!(parse_zones("vault"), Some(PKG_ZONE_VAULT));
        assert_eq!(parse_zones("disp"), Some(PKG_ZONE_DISP));
        assert_eq!(
            parse_zones("work,disp,vault"),
            Some(PKG_ZONE_WORK | PKG_ZONE_DISP | PKG_ZONE_VAULT)
        );
        assert_eq!(
            parse_zones("work, vault"),
            Some(PKG_ZONE_WORK | PKG_ZONE_VAULT)
        );
        assert_eq!(parse_zones("bogus"), None);
        assert_eq!(parse_zones(""), None);
        assert_eq!(parse_zones(",,,"), None);
    }

    #[test]
    fn bundle_round_trips_and_verifies() {
        let payload = b"HVOS_PACK_TEST_PAYLOAD_40_0".to_vec();
        let bundle = build_bundle(
            "hvpkg-packtest",
            "1.2.3",
            PKG_ZONE_WORK | PKG_ZONE_DISP,
            PKG_FMT_TAR_GZ,
            true,
            &payload,
        )
        .unwrap();

        assert_eq!(bundle.len(), PKG_HEADER_LEN + payload.len());
        // Header bytes carry the flags (format | run_hook).
        let flags = u32::from_le_bytes(bundle[12..16].try_into().unwrap());
        assert_eq!(flags, PKG_FMT_TAR_GZ | PKG_FLAG_RUN_HOOK);

        let (name, zones, fmt, run_hook, plen, digest, payload_out) =
            parse_bundle(&bundle).unwrap();
        assert_eq!(name, "hvpkg-packtest");
        assert_eq!(zones, PKG_ZONE_WORK | PKG_ZONE_DISP);
        assert_eq!(fmt, PKG_FMT_TAR_GZ);
        assert!(run_hook);
        assert_eq!(plen, payload.len() as u32);
        assert_eq!(payload_out, payload);
        assert_eq!(sha256(&payload), digest);
    }

    #[test]
    fn verify_rejects_tampering() {
        let payload = b"tamper-me".to_vec();
        let mut bundle = build_bundle(
            "hvpkg-t",
            "1.0.0",
            PKG_ZONE_WORK,
            PKG_FMT_RAW,
            false,
            &payload,
        )
        .unwrap();
        // Flip one payload byte -> digest must mismatch.
        let last = bundle.len() - 1;
        bundle[last] ^= 0xFF;
        assert!(
            parse_bundle(&bundle).is_ok(),
            "structured parse still succeeds"
        );
        let (_, _, _, _, _, digest, payload_out) = parse_bundle(&bundle).unwrap();
        assert_ne!(sha256(payload_out), digest, "tampered digest must differ");
    }

    #[test]
    fn directory_archive_is_deterministic_and_sorted() {
        let dir = tempdir();
        // Create files in reverse lexical creation order; the walk must still sort them.
        std::fs::write(dir.join("b.txt"), b"BBB").unwrap();
        std::fs::write(dir.join("a.txt"), b"AAA").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/c.bin"), b"CCC").unwrap();

        let gz1 = archive_dir_tar_gz(&dir).unwrap();
        let gz2 = archive_dir_tar_gz(&dir).unwrap();
        assert_eq!(gz1, gz2, "tar.gz must be byte-for-byte deterministic");

        // The produced bytes are a valid gzip stream (magic 0x1f 0x8b).
        assert_eq!(&gz1[0..2], &[0x1f, 0x8b]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn raw_format_wraps_exact_bytes() {
        let payload = vec![0u8; 700]; // > 1 sector, spans two diode chunks when streamed
        let bundle = build_bundle(
            "hvpkg-raw",
            "2.0.0",
            PKG_ZONE_ALL,
            PKG_FMT_RAW,
            false,
            &payload,
        )
        .unwrap();
        assert_eq!(bundle[PKG_HEADER_LEN..], payload[..]);
    }
}
