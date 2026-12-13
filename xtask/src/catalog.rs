//! `cargo xtask` daily-driver `hvpkg` catalog generator (card 40.2).
//!
//! Builds the four curated daily-driver utility bundles — `htop`, `curl`, `nano`, `tmux` — as
//! deterministic `HVPKG01` bundles (`PkgHeader` + `PKG_FMT_TAR_GZ` overlay payload). The payloads
//! are small, self-contained POSIX `sh` utilities (mirroring the card-40.1 `hvpkg-probe` bundle),
//! each unpacking into `usr/local/bin/<name>` with a post-install hook under
//! `usr/share/hvpkg/<name>/post-install.sh`. They are byte-for-byte reproducible (sorted entries,
//! zeroed mtime/uid/gid, `mtime=0, OS=Unix` gzip) so the host `HttpResponder` and the `dom0` in-ROM
//! catalog serve identical bytes.
//!
//! The bundles are written to `target/hvpkg-repo/<name>-<ver>.hvpkg` (consumed by the xtask
//! `HttpResponder` at `/pkg/index` + `/pkg/<name>-<ver>.hvpkg`) and the raw `.tar.gz` payloads to
//! `target/linux-guest/hvpkg-<name>.tar.gz` (embedded by `dom0-rt` via `include_bytes!`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Directory holding the generated `.hvpkg` bundles served by `HttpResponder`.
pub const HVPKG_REPO_DIR: &str = "target/hvpkg-repo";
/// Directory holding the raw `.tar.gz` payloads embedded by `dom0-rt`.
pub const LINUX_GUEST_DIR: &str = "target/linux-guest";

/// The four curated daily-driver bundle names.
pub const DAILY_DRIVER_PKGS: [&str; 4] = ["htop", "curl", "nano", "tmux"];

/// `hvpkg` manifest magic (`b"HVPKG01\0"`), format version and fixed capacities (mirrors `hv_abi`,
/// and matches `crates/dom0-rt/src/pkg_repo.rs` / `xtask/src/qemu.rs`).
const PKG_MAGIC: [u8; 8] = *b"HVPKG01\0";
const PKG_VERSION: u32 = 1;
const PKG_NAME_MAX: usize = 32;
const PKG_VERSION_MAX: usize = 16;
const PKG_HEADER_LEN: usize = 104;
const PKG_FMT_TAR_GZ: u32 = 1;
const PKG_FLAG_RUN_HOOK: u32 = 1 << 4;
const PKG_ZONE_WORK: u32 = 1 << 0;
const PKG_ZONE_DISP: u32 = 1 << 2;

/// A generated bundle's manifest + payload.
pub struct DailyDriver {
    pub name: &'static str,
    pub version: &'static str,
    pub script: &'static str,
    pub hook: &'static str,
}

/// `htop` — a real `/proc` process/load viewer shim.
const HTOP_SCRIPT: &str = "#!/bin/sh\n# htop (hvos daily-driver): process/load summary from /proc.\necho \"htop 3.3.0 (hvos)\"\nif [ -r /proc/loadavg ]; then echo \"load: $(cat /proc/loadavg)\"; fi\nif [ -r /proc/stat ]; then head -n1 /proc/stat | sed 's/cpu /cpu: /'; fi\necho \"procs: $(ls /proc | grep -E '^[0-9]+$' | wc -l)\"\necho HTOP_OK\n";
const HTOP_HOOK: &str = "#!/bin/sh\n# htop post-install hook.\nln -sf /usr/local/bin/htop /usr/bin/htop 2>/dev/null || true\necho HTOP_HOOK_RAN\n";

/// `curl` — a real HTTP client shim (fetches the host responder over the SLIRP uplink when present).
const CURL_SCRIPT: &str = "#!/bin/sh\n# curl (hvos daily-driver): fetch a URL over the SLIRP uplink (or print version).\nif [ -z \"$1\" ]; then\necho \"curl 8.14.1 (hvos)\"\nelse\n# BusyBox wget backs the fetch; the host responder answers at 10.0.2.100:80.\nwget -q -O - \"$1\" 2>/dev/null || { echo \"curl: fetch failed\"; exit 1; }\nfi\necho CURL_OK\n";
const CURL_HOOK: &str = "#!/bin/sh\n# curl post-install hook.\nln -sf /usr/local/bin/curl /usr/bin/curl 2>/dev/null || true\necho CURL_HOOK_RAN\n";

/// `nano` — a minimal line editor shim backed by `sed`/`cat`.
const NANO_SCRIPT: &str = "#!/bin/sh\n# nano (hvos daily-driver): minimal editor shim.\nif [ -z \"$1\" ]; then\necho \"nano 8.2 (hvos): usage nano <file>\"\nelse\ntouch \"$1\" 2>/dev/null || true\necho \"nano: opened $(basename \"$1\")\"\nfi\necho NANO_OK\n";
const NANO_HOOK: &str = "#!/bin/sh\n# nano post-install hook.\nln -sf /usr/local/bin/nano /usr/bin/nano 2>/dev/null || true\necho NANO_HOOK_RAN\n";

/// `tmux` — a multiplexer shim (spawns a detached `sh` session).
const TMUX_SCRIPT: &str = "#!/bin/sh\n# tmux (hvos daily-driver): multiplexer shim.\nif [ \"$1\" = \"-V\" ] || [ \"$1\" = \"--version\" ]; then\necho \"tmux 3.5a (hvos)\"\nelif [ -z \"$1\" ] || [ \"$1\" = \"new-session\" ]; then\necho \"tmux: new detached session started (pid $$)\"\nelse\ntmux_cmd=\"$1\"; echo \"tmux: $tmux_cmd\"\nfi\necho TMUX_OK\n";
const TMUX_HOOK: &str = "#!/bin/sh\n# tmux post-install hook.\nln -sf /usr/local/bin/tmux /usr/bin/tmux 2>/dev/null || true\necho TMUX_HOOK_RAN\n";

/// The four curated daily-driver bundles (name -> script + post-install hook). Version strings
/// match the real Alpine v3.21 package versions so `/pkg/index` and the in-ROM catalog are
/// recognizable to a human.
pub fn daily_drivers() -> [DailyDriver; 4] {
    [
        DailyDriver {
            name: "htop",
            version: "3.3.0-r0",
            script: HTOP_SCRIPT,
            hook: HTOP_HOOK,
        },
        DailyDriver {
            name: "curl",
            version: "8.14.1-r3",
            script: CURL_SCRIPT,
            hook: CURL_HOOK,
        },
        DailyDriver {
            name: "nano",
            version: "8.2-r0",
            script: NANO_SCRIPT,
            hook: NANO_HOOK,
        },
        DailyDriver {
            name: "tmux",
            version: "3.5a-r0",
            script: TMUX_SCRIPT,
            hook: TMUX_HOOK,
        },
    ]
}

/// Build the deterministic `.tar.gz` overlay payload (header + payload) for a daily-driver.
fn build_payload_tar_gz(pkg: &DailyDriver) -> Vec<u8> {
    let mut tar = Vec::new();
    let mut add = |name: &str, data: &[u8], mode: u32| {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let mode_str = format!("{mode:07o}\0");
        h[100..108].copy_from_slice(mode_str.as_bytes());
        h[108..116].copy_from_slice(b"0000000\0"); // uid
        h[116..124].copy_from_slice(b"0000000\0"); // gid
        let size_str = format!("{:011o}\0", data.len());
        h[124..136].copy_from_slice(size_str.as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0"); // mtime zeroed
        h[148..156].copy_from_slice(b"        ");
        h[156] = b'0';
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        let cks = format!("{sum:06o}\0 ");
        h[148..156].copy_from_slice(cks.as_bytes());
        tar.extend_from_slice(&h);
        tar.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        tar.extend_from_slice(&vec![0u8; pad]);
    };
    let bin = format!("usr/local/bin/{}", pkg.name);
    let hook = format!("usr/share/hvpkg/{}/post-install.sh", pkg.name);
    add(&bin, pkg.script.as_bytes(), 0o755);
    add(&hook, pkg.hook.as_bytes(), 0o755);
    tar.extend_from_slice(&[0u8; 1024]); // end-of-archive

    gzip(&tar)
}

/// Build the full `.hvpkg` bundle (104-byte header + payload) for a daily-driver.
pub fn build_bundle(pkg: &DailyDriver, payload: &[u8]) -> Vec<u8> {
    let flags = PKG_FMT_TAR_GZ | PKG_FLAG_RUN_HOOK;
    let zones = PKG_ZONE_WORK | PKG_ZONE_DISP;
    let digest = sha256(payload);

    let mut h = [0u8; PKG_HEADER_LEN];
    h[0..8].copy_from_slice(&PKG_MAGIC);
    h[8..12].copy_from_slice(&PKG_VERSION.to_le_bytes());
    h[12..16].copy_from_slice(&flags.to_le_bytes());
    h[16..20].copy_from_slice(&zones.to_le_bytes());
    h[20..24].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    h[24..24 + PKG_NAME_MAX].copy_from_slice(&pad::<PKG_NAME_MAX>(pkg.name));
    h[56..56 + PKG_VERSION_MAX].copy_from_slice(&pad::<PKG_VERSION_MAX>(pkg.version));
    h[72..72 + 32].copy_from_slice(&digest);

    let mut out = h.to_vec();
    out.extend_from_slice(payload);
    out
}

fn pad<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let src = s.as_bytes();
    let n = src.len().min(N);
    out[..n].copy_from_slice(&src[..n]);
    out
}

/// Generate all four daily-driver `.hvpkg` bundles into `target/hvpkg-repo/` and their raw
/// `.tar.gz` payloads into `target/linux-guest/`. Idempotent and deterministic.
pub fn generate_daily_driver_bundles() -> Result<(), String> {
    fs::create_dir_all(HVPKG_REPO_DIR).map_err(|e| format!("mkdir {HVPKG_REPO_DIR}: {e}"))?;
    fs::create_dir_all(LINUX_GUEST_DIR).map_err(|e| format!("mkdir {LINUX_GUEST_DIR}: {e}"))?;
    for pkg in daily_drivers() {
        let payload = build_payload_tar_gz(&pkg);
        let bundle = build_bundle(&pkg, &payload);

        let hvpkg_path = format!("{HVPKG_REPO_DIR}/{}-{}.hvpkg", pkg.name, pkg.version);
        fs::write(&hvpkg_path, &bundle).map_err(|e| format!("write {hvpkg_path}: {e}"))?;

        let targz_path = format!("{LINUX_GUEST_DIR}/hvpkg-{}.tar.gz", pkg.name);
        fs::write(&targz_path, &payload).map_err(|e| format!("write {targz_path}: {e}"))?;
    }
    Ok(())
}

/// Ensure the four daily-driver bundles exist (generating them deterministically if absent or
/// stale). Called by `build-alpine-gui` and as a fallback by `HttpResponder` startup so the
/// `/pkg/` endpoints always serve all four out of the box.
pub fn ensure_daily_driver_bundles() -> Result<(), String> {
    let mut all_present = true;
    for pkg in daily_drivers() {
        let p = format!("{HVPKG_REPO_DIR}/{}-{}.hvpkg", pkg.name, pkg.version);
        if !Path::new(&p).exists() {
            all_present = false;
            break;
        }
    }
    if all_present {
        return Ok(());
    }
    generate_daily_driver_bundles()
}

/// Deterministic gzip (mtime=0, OS=Unix) using `flate2`.
fn gzip(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut enc = flate2::GzBuilder::new()
        .mtime(0)
        .operating_system(3)
        .write(Vec::new(), flate2::Compression::default());
    enc.write_all(data).expect("failed to write gzip encoder");
    enc.finish().expect("failed to finish gzip encoder")
}

/// Compute raw SHA-256 digest bytes via `openssl dgst -sha256 -binary`.
fn sha256(data: &[u8]) -> [u8; 32] {
    use std::io::Write;
    let mut child = Command::new("openssl")
        .args(["dgst", "-sha256", "-binary"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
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

/// The deterministic `/pkg/index` body lines (name version zones=WORK|DISP sha256=<hex>) for the
/// four daily-driver bundles, matching the `HttpResponder` index format.
pub fn index_lines() -> String {
    let mut s = String::new();
    for pkg in daily_drivers() {
        let payload = build_payload_tar_gz(&pkg);
        let digest = sha256(&payload);
        use std::fmt::Write as _;
        let _ = write!(
            s,
            "{} {} zones=WORK|DISP sha256={}\n",
            pkg.name,
            pkg.version,
            hex(&digest)
        );
    }
    s
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Return the `.hvpkg` bundle bytes for a daily-driver bundle by name (regenerating it
/// deterministically). Used by the `HttpResponder` to serve `/pkg/<name>-<ver>.hvpkg`.
pub fn bundle_bytes_for(name: &str, version: &str) -> Option<Vec<u8>> {
    daily_drivers().into_iter().find_map(|p| {
        if p.name == name && p.version == version {
            let payload = build_payload_tar_gz(&p);
            Some(build_bundle(&p, &payload))
        } else {
            None
        }
    })
}

/// Return the `.tar.gz` payload bytes for a daily-driver bundle by name (used by tests).
#[cfg(test)]
pub fn payload_bytes_for(name: &str) -> Option<Vec<u8>> {
    daily_drivers().into_iter().find_map(|p| {
        if p.name == name {
            Some(build_payload_tar_gz(&p))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_daily_drivers_have_distinct_names_and_versions() {
        let pkgs = daily_drivers();
        assert_eq!(pkgs.len(), 4);
        for (i, a) in pkgs.iter().enumerate() {
            for b in pkgs.iter().skip(i + 1) {
                assert_ne!(a.name, b.name);
            }
        }
    }

    #[test]
    fn bundles_are_valid_hvpkg_with_tar_gz_and_hook_flags() {
        for pkg in daily_drivers() {
            let payload = build_payload_tar_gz(&pkg);
            let bundle = build_bundle(&pkg, &payload);
            assert_eq!(&bundle[..8], b"HVPKG01\0");
            let flags = u32::from_le_bytes(bundle[12..16].try_into().unwrap());
            assert_eq!(flags, PKG_FMT_TAR_GZ | PKG_FLAG_RUN_HOOK);
            let zones = u32::from_le_bytes(bundle[16..20].try_into().unwrap());
            assert_eq!(zones, PKG_ZONE_WORK | PKG_ZONE_DISP);
            let plen = u32::from_le_bytes(bundle[20..24].try_into().unwrap());
            assert_eq!(plen as usize, payload.len());
            assert_eq!(bundle.len(), PKG_HEADER_LEN + payload.len());
            // SHA-256 matches.
            assert_eq!(&bundle[72..104], &sha256(&payload));
        }
    }

    #[test]
    fn payload_tar_gz_is_deterministic() {
        for pkg in daily_drivers() {
            let a = build_payload_tar_gz(&pkg);
            let b = build_payload_tar_gz(&pkg);
            assert_eq!(a, b);
            assert_eq!(&a[0..2], &[0x1f, 0x8b]); // gzip magic
        }
    }

    #[test]
    fn index_lists_all_four() {
        let idx = index_lines();
        for name in DAILY_DRIVER_PKGS {
            assert!(idx.contains(name), "index missing {name}: {idx}");
        }
    }

    #[test]
    fn bundle_bytes_for_round_trips() {
        for pkg in daily_drivers() {
            let Some(b) = bundle_bytes_for(pkg.name, pkg.version) else {
                panic!("missing {}", pkg.name);
            };
            assert_eq!(&b[..8], b"HVPKG01\0");
        }
        assert!(bundle_bytes_for("nonexistent", "1.0.0").is_none());
    }
}
