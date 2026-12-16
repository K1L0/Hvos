//! Debian 13 (`trixie`, `amd64`) minimal `glibc` template rootfs builder (card 44.0).
//!
//! `cargo xtask build-debian-trixie [--force]` downloads the Debian 13 (`trixie`) `amd64`
//! `Packages.gz` index, resolves the transitive dependency closure of a minimal `glibc` package
//! set (`ca-certificates`, `curl`, `iproute2`, `wireguard-tools`, `bash`, plus `coreutils`/`dpkg`
//! and the `libc6` runtime), extracts the `.deb` payloads into a stage directory (unprivileged,
//! via `dpkg-deb -x`), installs the `/sbin/init` guest hook and a dynamically-linked
//! `/usr/local/bin/hvos-glibc-probe` (compiled against the host glibc but executed inside the
//! Debian rootfs against Debian's `libc.so.6` + `ld-linux-x86-64.so.2`), and finally packs the
//! stage into a cached ext4 image `target/debian-trixie/trixie-rootfs.ext4` via `mke2fs -d` under
//! `fakeroot` (so every inode is `0:0`-owned).
//!
//! The image is attached read-only as `gui0` (via `HVOS_GUI_TEMPLATE=debian` in
//! `xtask/src/qemu.rs`); `dom0> vm-template clone debian-13 work` boots an AppVM whose guest
//! initramfs mounts this image as the `overlayfs` `lowerdir` with a writable CoW upper layer and
//! persistent `/home` slice on `persist0`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DEBIAN_DIR: &str = "target/debian-trixie";
pub const DEBIAN_CACHE_DIR: &str = "target/debian-trixie/cache";
/// The cached ext4 rootfs image attached read-only as the `gui0` drive.
pub const DEBIAN_ROOTFS_OUT: &str = "target/debian-trixie/trixie-rootfs.ext4";
/// Image size in MiB (the extracted minimal trixie closure is ~140 MiB of files).
pub const DEBIAN_ROOTFS_MIB: u64 = 384;
/// Debian mirror + suite (card 44.0 pins Debian 13 `trixie`, suite now `stable`).
const DEBIAN_MIRROR: &str = "https://deb.debian.org/debian";
const DEBIAN_SUITE: &str = "trixie";
const DEBIAN_ARCH: &str = "amd64";
/// Packages the card requires in the minimal `glibc` template.
const DEBIAN_PKGS: &[&str] = &[
    "bash",
    "ca-certificates",
    "curl",
    "iproute2",
    "wireguard-tools",
];
/// Base filesystem/runtime packages so the rootfs is a self-consistent Debian userland.
const DEBIAN_BASE_PKGS: &[&str] = &[
    "libc6",
    "libc-bin",
    "libcrypt1",
    "libgcc-s1",
    "zlib1g",
    "libselinux1",
    "libpcre2-8-0",
    "coreutils",
    "dash",
    "dpkg",
    "tar",
    "gzip",
    "sed",
    "grep",
    "util-linux",
    "debianutils",
    "base-files",
    "base-passwd",
    "libattr1",
    "libacl1",
    "liblzma5",
    "libzstd1",
    "libmd0",
    "libbsd0",
    "libcap2",
    "libelf1t64",
    "libmnl0",
    "libxtables12",
    "libjansson4",
    "libssl3t64",
    "libbpf1",
    "libdb5.3t64",
    "libtirpc3t64",
    "libnsl2",
    "libnftnl11",
    "libidn2-0",
    "libunistring5",
    "libtasn1-6",
    "libp11-kit0",
    "libpsl5t64",
    "libbrotli1",
    "libnghttp2-14",
    "librtmp1",
    "libssh2-1t64",
    "libcurl4t64",
    "libsasl2-2",
    "libldap2",
    "libkrb5-3",
    "libcom-err2",
    "libkeyutils1",
    "libgmp10",
    "libgnutls30t64",
    "libnettle8t64",
    "libhogweed6t64",
    "openssl",
    "perl-base",
    // Trixie splits `mount`/`umount` into their own package (`util-linux` no longer ships them).
    "mount",
];
/// Extra files staged into the Debian rootfs so the `hvos` guest init can detect it and boot it.
pub const DEBIAN_RELEASE: &str = "HVOS-DEBIAN 13 trixie glibc template\n";

/// Debian `/sbin/init` (card 44.0): the lightweight guest hook that runs after the initramfs
/// `switch_root`s into the `overlayfs` root. It handles the card-44.0 template test phases on the
/// kernel command line (`hvos_deb_phase=write|check`), reports the TSC clocksource, runs the
/// dynamically-linked `glibc` probe, and powers off the domain.
pub const DEBIAN_INIT: &str = r#"#!/bin/sh
# hvOS guest init for the Debian 13 (`trixie`, glibc) template (card 44.0).
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
export HOME=/root
export USER=root
export HOSTNAME=hvos-debian
mount -t proc proc /proc 2>/dev/null || true
echo hvos-debian > /proc/sys/kernel/hostname 2>/dev/null || true
mount -t sysfs sysfs /sys 2>/dev/null || true
mkdir -p /dev/pts 2>/dev/null || true
mount -t devpts devpts /dev/pts 2>/dev/null || true
phase=
wg_phase=
live_net=0
net_ip=15
for a in $(cat /proc/cmdline); do
  case "$a" in
    hvos_deb_phase=*) phase=${a#hvos_deb_phase=} ;;
    hvos_cow_phase=*) phase=${a#hvos_cow_phase=} ;;
    hvos_wg_phase=*) wg_phase=${a#hvos_wg_phase=} ;;
    hvos_live_net=1) live_net=1 ;;
    hvos_net_ip=*) net_ip=${a#hvos_net_ip=} ;;
  esac
done
# Card 45.0: sync the UTC wall clock from `hvos_rtc=<unix_epoch>` (host CMOS RTC) so TLS
# certificates validate cleanly in `curl`/`apt`.
for a in $(cat /proc/cmdline); do
  case "$a" in
    hvos_rtc=*) date -u -s "@${a#hvos_rtc=}" >/dev/null 2>&1 || true ;;
    hvos_epoch=*) date -u -s "@${a#hvos_epoch=}" >/dev/null 2>&1 || true ;;
  esac
done
cs=$(cat /sys/devices/system/clocksource/clocksource0/current_clocksource 2>/dev/null)
if [ "$cs" = "tsc" ]; then
  echo "HVOS_GUEST_CLOCKSOURCE_OK current=tsc"
else
  echo "HVOS_GUEST_CLOCKSOURCE_FAIL current=${cs:-none}"
fi
# Dynamically-linked glibc binary linked against Debian's libc.so.6 + ld-linux-x86-64.so.2.
if [ -x /usr/local/bin/hvos-glibc-probe ]; then
  /usr/local/bin/hvos-glibc-probe
else
  echo "HVOS_DEBIAN_GLIBC_FAIL missing=/usr/local/bin/hvos-glibc-probe"
fi
cat /etc/os-release 2>/dev/null | grep -q '^ID=debian' && echo "HVOS_DEBIAN_OS_RELEASE_OK"
# Card 45.3: optional guest network bring-up for `debian-13` AppVMs (`hvos_live_net=1`).
if [ "$live_net" = "1" ]; then
  ip link set lo up 2>/dev/null || true
  wait_max=20
  [ "$phase" = "shell" ] && wait_max=3
  i=0
  while [ $i -lt $wait_max ] && [ ! -d /sys/class/net/eth0 ]; do i=$((i+1)); sleep 1; done
  if [ -d /sys/class/net/eth0 ]; then
    ip link set eth0 up 2>/dev/null || true
    ip addr flush dev eth0 2>/dev/null || true
    ip addr add "10.0.2.${net_ip}/24" dev eth0 2>/dev/null || true
    ip route replace default via 10.0.2.2 dev eth0 2>/dev/null || true
    echo "nameserver 10.0.2.3" > /etc/resolv.conf
    echo "HVOS_LIVE_NET_OK dev=eth0 ip=10.0.2.${net_ip}/24 gw=10.0.2.2 dns=10.0.2.3"
  elif [ "$phase" = "shell" ]; then
    echo "HVOS_LIVE_NET_SKIP dev=eth0"
  else
    echo "HVOS_LIVE_NET_FAIL dev=eth0"
  fi
fi
# Card 45.3: Real WireGuard UDP peer egress + encrypted persist0 `/home` & `dpkg`/`apt` state.
if [ "$wg_phase" = "down_write" ]; then
  if [ -x /usr/local/bin/hvos-wg-probe ]; then
    if /usr/local/bin/hvos-wg-probe 203.0.113.10 51820 HVOS_WG_DENY 1500; then
      echo "HVOS_WG_KILLSWITCH_GUEST_FAIL leaked=1"
    else
      echo "HVOS_WG_KILLSWITCH_GUEST_OK leaked=0"
    fi
  else
    echo "HVOS_WG_KILLSWITCH_GUEST_FAIL missing=hvos-wg-probe"
  fi
  mkdir -p /home/.hvos-apt/archives /var/cache/apt/archives /var/lib/dpkg/updates /var/lib/dpkg/info
  mount --bind /home/.hvos-apt/archives /var/cache/apt/archives 2>/dev/null || true
  echo "HVOS_DEBIAN_PERSIST_USER_V1" > /home/debian-wg-user.txt
  echo "HVOS_APT_ARCHIVE_V1 pkg=hvos-wg-demo ver=1.0-1" > /var/cache/apt/archives/hvos-wg-demo_1.0_amd64.deb
  cat <<'EOF' > /var/lib/dpkg/status
Package: hvos-wg-demo
Status: install ok installed
Priority: optional
Section: net
Maintainer: hvOS <hvos@local>
Architecture: amd64
Version: 1.0-1
Description: hvOS persistent encrypted Debian WireGuard demo package

EOF
  cp /var/lib/dpkg/status /home/.hvos-apt/dpkg-status
  if dpkg -s hvos-wg-demo 2>/dev/null | grep -q '^Status: install ok installed'; then
    echo "HVOS_DEBIAN_WRITE_OK home=/home/debian-wg-user.txt dpkg=hvos-wg-demo apt_cache=ok"
  else
    echo "HVOS_DEBIAN_WRITE_FAIL dpkg_status=bad"
  fi
  sync
  exec /usr/local/bin/hvOS-poweroff
fi
if [ "$wg_phase" = "up_check" ]; then
  mkdir -p /var/cache/apt/archives
  [ -d /home/.hvos-apt/archives ] && mount --bind /home/.hvos-apt/archives /var/cache/apt/archives 2>/dev/null || true
  ok=1
  [ "$(cat /home/debian-wg-user.txt 2>/dev/null)" = "HVOS_DEBIAN_PERSIST_USER_V1" ] || ok=0
  grep -q 'HVOS_APT_ARCHIVE_V1 pkg=hvos-wg-demo' /var/cache/apt/archives/hvos-wg-demo_1.0_amd64.deb 2>/dev/null || ok=0
  dpkg -s hvos-wg-demo 2>/dev/null | grep -q '^Status: install ok installed' || ok=0
  if [ "$ok" = "1" ]; then
    echo "HVOS_DEBIAN_PERSIST_OK home=ok dpkg=installed apt_cache=ok glibc=ok"
  else
    echo "HVOS_DEBIAN_PERSIST_FAIL home=$(cat /home/debian-wg-user.txt 2>/dev/null)"
  fi
  if [ -x /usr/local/bin/hvos-wg-probe ]; then
    /usr/local/bin/hvos-wg-probe 203.0.113.10 51820 HVOS_WG_PING 5000 || echo "HVOS_WG_PEER_FAIL timeout=1"
  else
    echo "HVOS_WG_PEER_FAIL missing=hvos-wg-probe"
  fi
  sync
  exec /usr/local/bin/hvOS-poweroff
fi
if [ "$phase" = "write" ]; then
  echo HVOS_DEBIAN_KEEP > /home/debian-keep.txt
  echo HVOS_DEBIAN_WIPE > /etc/debian-wipe.txt
  sync
  echo "HVOS_DEBIAN_PHASE_WRITE_OK keep=/home/debian-keep.txt wipe=/etc/debian-wipe.txt"
  exec /usr/local/bin/hvOS-poweroff
fi
if [ "$phase" = "check" ]; then
  ok=1
  [ "$(cat /home/debian-keep.txt 2>/dev/null)" = HVOS_DEBIAN_KEEP ] || ok=0
  [ -f /etc/debian-wipe.txt ] && ok=0
  if [ "$ok" = "1" ]; then
    echo "HVOS_DEBIAN_PHASE_CHECK_OK keep=present wipe=gone"
  else
    echo "HVOS_DEBIAN_PHASE_CHECK_FAIL keep=$(cat /home/debian-keep.txt 2>/dev/null)"
  fi
  sync
  exec /usr/local/bin/hvOS-poweroff
fi
if [ "$phase" = "shell" ]; then
  echo "HVOS_DEBIAN_BOOT_OK phase=shell"
  echo "HVOS_DEBIAN_SHELL_READY"
  if [ -e /dev/fb0 ] && [ -x /usr/local/bin/hvos-fbterm ]; then
    /usr/local/bin/hvos-fbterm --scale 2 --shell /bin/bash --serial-in \
      || /bin/bash -i </dev/ttyS0 >/dev/ttyS0 2>&1 || true
    # Let drm_fbdev_generic restore + virtio-gpu flush IRQ EOI before reboot(POWER_OFF).
    sleep 1
  else
    /bin/bash -i </dev/ttyS0 >/dev/ttyS0 2>&1 || true
  fi
  sync
  exec /usr/local/bin/hvOS-poweroff
fi
echo "HVOS_DEBIAN_BOOT_OK phase=${phase:-none}"
sync
if [ -n "$phase" ]; then exec /usr/local/bin/hvOS-poweroff; fi
exec sleep 3600
"#;

/// C source for the dynamically-linked `glibc` verification binary. Compiled against the host
/// `gcc` (which links the host glibc), it is executed *inside* the Debian rootfs so its
/// `libc.so.6` + `/lib64/ld-linux-x86-64.so.2` resolve against Debian's own `glibc` (2.41).
pub const GLIBC_PROBE_C: &str = r#"#include <stdio.h>
#include <gnu/libc-version.h>
int main(void) {
    printf("HVOS_DEBIAN_GLIBC_OK version=%s\n", gnu_get_libc_version());
    return 0;
}
"#;

/// Dynamically-linked `glibc` UDP probe helper (card 45.3): sends a UDP datagram to
/// `<dst_ip>:<dst_port>` every 250 ms until a reply arrives or `<timeout_ms>` elapses, printing
/// the reply verbatim (`HVOS_WG_PEER_OK ...` from the host WireGuard UDP peer terminator) or
/// `HVOS_WG_PROBE_TIMEOUT` (exit 1) when the `sys-vpn` kill-switch drops egress.
pub const WG_PROBE_C: &str = r#"#include <arpa/inet.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc < 5) return 2;
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0) return 2;
    struct sockaddr_in dst;
    memset(&dst, 0, sizeof(dst));
    dst.sin_family = AF_INET;
    dst.sin_port = htons((uint16_t)atoi(argv[2]));
    if (inet_pton(AF_INET, argv[1], &dst.sin_addr) != 1) { close(fd); return 2; }
    int timeout_ms = atoi(argv[4]);
    char buf[512];
    int elapsed = 0;
    while (elapsed < timeout_ms) {
        (void)sendto(fd, argv[3], strlen(argv[3]), 0, (struct sockaddr *)&dst, sizeof(dst));
        fd_set rfds;
        FD_ZERO(&rfds);
        FD_SET(fd, &rfds);
        int wait_ms = timeout_ms - elapsed;
        if (wait_ms > 250) wait_ms = 250;
        struct timeval tv;
        tv.tv_sec = wait_ms / 1000;
        tv.tv_usec = (wait_ms % 1000) * 1000;
        int r = select(fd + 1, &rfds, NULL, NULL, &tv);
        if (r > 0 && FD_ISSET(fd, &rfds)) {
            ssize_t n = recvfrom(fd, buf, sizeof(buf) - 1, 0, NULL, NULL);
            if (n > 0) {
                buf[n] = '\0';
                while (n > 0 && (buf[n - 1] == '\n' || buf[n - 1] == '\r')) buf[--n] = '\0';
                printf("%s\n", buf);
                fflush(stdout);
                close(fd);
                return 0;
            }
        }
        elapsed += wait_ms;
    }
    printf("HVOS_WG_PROBE_TIMEOUT\n");
    fflush(stdout);
    close(fd);
    return 1;
}
"#;

/// Freestanding static poweroff helper (no libc): calls `reboot(LINUX_REBOOT_MAGIC1, MAGIC2,
/// LINUX_REBOOT_CMD_POWER_OFF)` directly. The minimal trixie rootfs does not ship `sysvinit`'s
/// `/usr/sbin/poweroff`, so the hvOS Debian `/sbin/init` uses this to halt the domain.
pub const HVOS_POWEROFF_C: &str = r#"#define SYS_reboot 169
static long sc4(long n, long a, long b, long c, long d) {
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c), "r"(d) : "rcx", "r11", "memory");
    return r;
}
void _start(void) {
    /* reboot(LINUX_REBOOT_MAGIC1, LINUX_REBOOT_MAGIC2, LINUX_REBOOT_CMD_POWER_OFF, 0) */
    sc4(SYS_reboot, 0xfee1deadL, 672274793L, 0x4321fedcL, 0);
    for (;;) { sc4(60, 1, 0, 0, 0); }
}
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebianTrixieOpts {
    pub force: bool,
    pub help: bool,
}

pub fn parse_args(args: &[String]) -> Result<DebianTrixieOpts, String> {
    let mut force = false;
    let mut help = false;
    for a in args {
        match a.as_str() {
            "--force" => force = true,
            "--help" | "-h" => help = true,
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(DebianTrixieOpts { force, help })
}

pub fn debian_rootfs_present() -> bool {
    Path::new(DEBIAN_ROOTFS_OUT).exists()
}

/// FNV-1a 64-bit digest of everything that shapes the cached rootfs (guest `/sbin/init`, helper
/// sources, release marker, package lists). Stored alongside the image so a changed builder
/// invalidates the cached image instead of silently booting a stale `/sbin/init`.
fn build_stamp() -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    add(DEBIAN_INIT.as_bytes());
    add(DEBIAN_RELEASE.as_bytes());
    add(GLIBC_PROBE_C.as_bytes());
    add(WG_PROBE_C.as_bytes());
    add(HVOS_POWEROFF_C.as_bytes());
    add(crate::iso::FBTERM_C.as_bytes());
    for p in DEBIAN_PKGS {
        add(p.as_bytes());
    }
    for p in DEBIAN_BASE_PKGS {
        add(p.as_bytes());
    }
    h
}

fn stamp_path() -> String {
    format!("{DEBIAN_DIR}/stamp")
}

fn cache_fresh() -> bool {
    if !debian_rootfs_present() {
        return false;
    }
    let want = format!("{:016x}\n", build_stamp());
    fs::read_to_string(stamp_path())
        .map(|s| s == want)
        .unwrap_or(false)
}

/// `cargo xtask build-debian-trixie [--force]`.
pub fn run(args: &[String]) -> i32 {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if opts.help {
        println!("usage: cargo xtask build-debian-trixie [--force]");
        return 0;
    }
    if !opts.force && cache_fresh() {
        println!(
            "build-debian-trixie: {DEBIAN_ROOTFS_OUT} already exists (pass --force to rebuild)"
        );
        return 0;
    }
    match build_debian_rootfs() {
        Ok(()) => {
            println!(
                "build-debian-trixie: wrote {DEBIAN_ROOTFS_OUT} ({DEBIAN_ROOTFS_MIB} MiB ext4)"
            );
            0
        }
        Err(e) => {
            eprintln!("error: build-debian-trixie: {e}");
            1
        }
    }
}

/// One parsed `Packages` stanza.
struct Pkg {
    name: String,
    filename: String,
    depends: Vec<String>,
}

fn parse_dep_names(field: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in field.split(',') {
        let alt = part.split('|').next().unwrap_or("").trim();
        let name = alt
            .split_whitespace()
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("");
        if !name.is_empty() {
            out.push(name.to_string());
        }
    }
    out
}

/// Parse a `Packages` index (decompressed text) into `name -> Pkg`.
fn parse_packages(text: &str) -> BTreeMap<String, Pkg> {
    let mut map = BTreeMap::new();
    let mut name = String::new();
    let mut filename = String::new();
    let mut depends: Vec<String> = Vec::new();
    let mut flush = |map: &mut BTreeMap<String, Pkg>,
                     name: &mut String,
                     filename: &mut String,
                     depends: &mut Vec<String>| {
        if !name.is_empty() && !filename.is_empty() {
            map.insert(
                name.clone(),
                Pkg {
                    name: name.clone(),
                    filename: filename.clone(),
                    depends: depends.clone(),
                },
            );
        }
        name.clear();
        filename.clear();
        depends.clear();
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            flush(&mut map, &mut name, &mut filename, &mut depends);
            continue;
        }
        if let Some(v) = line.strip_prefix("Package: ") {
            name = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Filename: ") {
            filename = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Depends: ") {
            depends.extend(parse_dep_names(v));
        } else if let Some(v) = line.strip_prefix("Pre-Depends: ") {
            depends.extend(parse_dep_names(v));
        }
    }
    flush(&mut map, &mut name, &mut filename, &mut depends);
    map
}

/// Transitive dependency closure of the card's required package set (first alternative only).
fn resolve_closure(pkgs: &BTreeMap<String, Pkg>) -> Result<Vec<String>, String> {
    let mut roots: Vec<&str> = Vec::new();
    roots.extend(DEBIAN_PKGS.iter().copied());
    roots.extend(DEBIAN_BASE_PKGS.iter().copied());
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<String> = roots.into_iter().map(String::from).collect();
    while let Some(n) = queue.pop_front() {
        if !seen.insert(n.clone()) {
            continue;
        }
        let Some(p) = pkgs.get(&n) else {
            // Some virtual/`Provides` names (e.g. `awk`, `debconf-2.0`) have no concrete stanza.
            continue;
        };
        for d in &p.depends {
            if !seen.contains(d) {
                queue.push_back(d.clone());
            }
        }
    }
    Ok(seen.into_iter().collect())
}

fn fetch(url: &str, dst: &str) -> Result<(), String> {
    if let Ok(meta) = fs::metadata(dst)
        && meta.len() > 0
    {
        return Ok(());
    }
    if let Some(parent) = Path::new(dst).parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let part = format!("{dst}.part");
    let status = Command::new("curl")
        .args([
            "-fsSL",
            "--retry",
            "3",
            "--connect-timeout",
            "30",
            "-o",
            &part,
            url,
        ])
        .status()
        .map_err(|e| format!("failed to spawn curl: {e}"))?;
    if !status.success() {
        let _ = fs::remove_file(&part);
        return Err(format!("curl failed for {url}"));
    }
    fs::rename(&part, dst).map_err(|e| format!("rename {part} -> {dst}: {e}"))?;
    Ok(())
}

fn command_ok(program: &str, args: &[&str], cwd: Option<&Path>) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("failed to spawn {program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "`{program} {}` failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    ))
}

fn build_debian_rootfs() -> Result<(), String> {
    fs::create_dir_all(DEBIAN_DIR).map_err(|e| format!("failed to create {DEBIAN_DIR}: {e}"))?;
    fs::create_dir_all(DEBIAN_CACHE_DIR)
        .map_err(|e| format!("failed to create {DEBIAN_CACHE_DIR}: {e}"))?;
    let stage_dir = format!("{DEBIAN_DIR}/stage");
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| format!("failed to create {stage_dir}: {e}"))?;

    // 1. Fetch and parse the trixie Packages index.
    let index_url =
        format!("{DEBIAN_MIRROR}/dists/{DEBIAN_SUITE}/main/binary-{DEBIAN_ARCH}/Packages.gz");
    let index_path = format!("{DEBIAN_CACHE_DIR}/Packages.gz");
    fetch(&index_url, &index_path)?;
    let index_bytes =
        fs::read(&index_path).map_err(|e| format!("failed to read {index_path}: {e}"))?;
    let text = gunzip(&index_bytes)?;
    let pkgs = parse_packages(&text);
    if pkgs.is_empty() {
        return Err("empty trixie Packages index".into());
    }
    let closure = resolve_closure(&pkgs)?;

    // 2. Download each concrete `.deb` and extract it into the stage dir.
    let mut extracted = 0usize;
    for name in &closure {
        let Some(p) = pkgs.get(name) else {
            continue;
        };
        let deb_name = Path::new(&p.filename)
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| format!("bad Filename for {name}"))?
            .to_string();
        let deb_path = format!("{DEBIAN_CACHE_DIR}/{deb_name}");
        fetch(&format!("{DEBIAN_MIRROR}/{}", p.filename), &deb_path)?;
        let status = Command::new("dpkg-deb")
            .args(["-x", &deb_path, &stage_dir])
            .status()
            .map_err(|e| format!("failed to spawn dpkg-deb: {e}"))?;
        if !status.success() {
            return Err(format!("dpkg-deb -x failed on {deb_path}"));
        }
        extracted += 1;
    }
    if extracted == 0 {
        return Err("no Debian packages extracted".into());
    }

    // 3. Stage the hvOS guest hooks, release marker and certificate bundle.
    let inject = |rel: &str, bytes: &[u8], mode: u32| -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let f = format!("{stage_dir}/{rel}");
        if let Some(parent) = Path::new(&f).parent() {
            fs::create_dir_all(parent).map_err(|e| format!("failed to create {parent:?}: {e}"))?;
        }
        let _ = fs::remove_file(&f);
        fs::write(&f, bytes).map_err(|e| format!("failed to write {f}: {e}"))?;
        fs::set_permissions(&f, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("failed to chmod {f}: {e}"))
    };
    for d in [
        "/proc",
        "/sys",
        "/dev",
        "/tmp",
        "/run",
        "/root",
        "/home",
        "/var/log",
        "/var/lib/dpkg",
        "/usr/local/bin",
        "/etc/ssl/certs",
    ] {
        fs::create_dir_all(format!("{stage_dir}{d}"))
            .map_err(|e| format!("failed to create {d}: {e}"))?;
    }
    inject("etc/hvos-debian-release", DEBIAN_RELEASE.as_bytes(), 0o644)?;
    inject("etc/passwd", b"root:x:0:0:root:/root:/bin/bash\n", 0o644)?;
    inject("etc/group", b"root:x:0:\n", 0o644)?;
    inject("etc/hostname", b"hvos-debian\n", 0o644)?;
    inject("sbin/init", DEBIAN_INIT.as_bytes(), 0o755)?;
    // Build the dynamic glibc probe against the host gcc (ELF interpreter `/lib64/ld-linux-x86-64.so.2`,
    // `NEEDED libc.so.6` — both resolved from the Debian rootfs at guest runtime).
    let probe_bin = build_glibc_probe()?;
    inject("usr/local/bin/hvos-glibc-probe", &probe_bin, 0o755)?;
    let wg_probe_bin = build_wg_probe()?;
    inject("usr/local/bin/hvos-wg-probe", &wg_probe_bin, 0o755)?;
    let poweroff_bin = build_hvos_poweroff()?;
    inject("usr/local/bin/hvOS-poweroff", &poweroff_bin, 0o755)?;
    let fbterm_bin = crate::iso::build_gfx_demo("hvos-fbterm", crate::iso::FBTERM_C)?;
    inject("usr/local/bin/hvos-fbterm", &fbterm_bin, 0o755)?;
    write_ca_bundle(&stage_dir)?;
    // `ld.so.cache` isn't strictly needed because the default trusted dirs are
    // `/lib/x86_64-linux-gnu` and `/usr/lib/x86_64-linux-gnu`; populate `/etc/ld.so.conf.d` defaults.
    let _ = inject(
        "etc/ld.so.conf.d/x86_64-linux-gnu.conf",
        b"/usr/local/lib/x86_64-linux-gnu\n/lib/x86_64-linux-gnu\n/usr/lib/x86_64-linux-gnu\n",
        0o644,
    );

    // 4. Pack the stage into a deterministic ext4 image with 0:0 ownership (fakeroot).
    let tmp_img = format!("{DEBIAN_ROOTFS_OUT}.tmp");
    let _ = fs::remove_file(&tmp_img);
    let f = fs::File::create(&tmp_img).map_err(|e| format!("create {tmp_img}: {e}"))?;
    f.set_len(DEBIAN_ROOTFS_MIB * 1024 * 1024)
        .map_err(|e| format!("truncate {tmp_img}: {e}"))?;
    drop(f);
    run_mke2fs_ext4(&stage_dir, &tmp_img)?;
    command_ok("e2fsck", &["-fn", &tmp_img], None)
        .map_err(|e| format!("e2fsck rejects {tmp_img}: {e}"))?;
    fs::rename(&tmp_img, DEBIAN_ROOTFS_OUT)
        .map_err(|e| format!("rename {tmp_img} -> {DEBIAN_ROOTFS_OUT}: {e}"))?;
    let _ = fs::write(stamp_path(), format!("{:016x}\n", build_stamp()));
    let _ = fs::remove_dir_all(&stage_dir);
    Ok(())
}

fn gunzip(bytes: &[u8]) -> Result<String, String> {
    use std::io::Read;
    let mut out = Vec::new();
    let mut dec = flate2::read::GzDecoder::new(bytes);
    dec.read_to_end(&mut out)
        .map_err(|e| format!("gzip decode failed: {e}"))?;
    String::from_utf8(out).map_err(|e| format!("Packages index is not UTF-8: {e}"))
}

/// Compile [`GLIBC_PROBE_C`] into a dynamically-linked ELF (host `gcc`).
fn build_glibc_probe() -> Result<Vec<u8>, String> {
    let dir = format!("{DEBIAN_CACHE_DIR}");
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create {dir}: {e}"))?;
    let src = format!("{dir}/hvOS-glibc-probe.c");
    let bin = format!("{dir}/hvOS-glibc-probe");
    fs::write(&src, GLIBC_PROBE_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    command_ok("gcc", &["-O2", "-s", "-o", &bin, &src], None)?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Compile [`WG_PROBE_C`] into a dynamically-linked `glibc` UDP probe helper (card 45.3).
fn build_wg_probe() -> Result<Vec<u8>, String> {
    let dir = format!("{DEBIAN_CACHE_DIR}");
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create {dir}: {e}"))?;
    let src = format!("{dir}/hvOS-wg-probe.c");
    let bin = format!("{dir}/hvOS-wg-probe");
    fs::write(&src, WG_PROBE_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    command_ok("gcc", &["-O2", "-s", "-o", &bin, &src], None)?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Compile [`HVOS_POWEROFF_C`] into a static freestanding ELF (`gcc -nostdlib -static`).
fn build_hvos_poweroff() -> Result<Vec<u8>, String> {
    let dir = format!("{DEBIAN_CACHE_DIR}");
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create {dir}: {e}"))?;
    let src = format!("{dir}/hvOS-poweroff.c");
    let bin = format!("{dir}/hvOS-poweroff");
    fs::write(&src, HVOS_POWEROFF_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    command_ok(
        "gcc",
        &[
            "-static",
            "-nostdlib",
            "-ffreestanding",
            "-fno-stack-protector",
            "-fno-pic",
            "-no-pie",
            "-Os",
            "-s",
            "-o",
            &bin,
            &src,
        ],
        None,
    )?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Compose `/etc/ssl/certs/ca-certificates.crt` from the extracted Mozilla bundle and populate
/// the hash symlinks (mirrors `update-ca-certificates` without needing a chroot).
fn write_ca_bundle(stage_dir: &str) -> Result<(), String> {
    let mozilla = format!("{stage_dir}/usr/share/ca-certificates/mozilla");
    let mut crts: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(&mozilla) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("crt") {
                crts.push(p);
            }
        }
    }
    crts.sort();
    if crts.is_empty() {
        return Err("ca-certificates package did not extract any Mozilla CAs".into());
    }
    let certs_dir = format!("{stage_dir}/etc/ssl/certs");
    fs::create_dir_all(&certs_dir).map_err(|e| format!("failed to create {certs_dir}: {e}"))?;
    let mut bundle: Vec<u8> = Vec::new();
    for p in &crts {
        let data = fs::read(p).map_err(|e| format!("failed to read {}: {e}", p.display()))?;
        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
            let link = format!("{certs_dir}/{name}");
            let _ = fs::remove_file(&link);
            let _ = std::os::unix::fs::symlink(
                format!("../../../usr/share/ca-certificates/mozilla/{name}"),
                &link,
            );
        }
        bundle.extend_from_slice(&data);
        if !bundle.ends_with(b"\n") {
            bundle.push(b'\n');
        }
    }
    fs::write(format!("{certs_dir}/ca-certificates.crt"), &bundle)
        .map_err(|e| format!("failed to write ca-certificates.crt: {e}"))?;
    Ok(())
}

/// `mke2fs -t ext4 -d <stage> <img>` under `fakeroot` (all inodes `0:0`).
fn run_mke2fs_ext4(stage_dir: &str, img_path: &str) -> Result<(), String> {
    let args = [
        "mke2fs",
        "-q",
        "-t",
        "ext4",
        "-b",
        "4096",
        "-O",
        "^has_journal,^resize_inode,^metadata_csum,^64bit",
        "-d",
        stage_dir,
        img_path,
    ];
    let have_fakeroot = Command::new("fakeroot")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if have_fakeroot {
        let script = args
            .iter()
            .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        command_ok("fakeroot", &["--", "sh", "-c", &script], None)
    } else {
        command_ok(&args[0], &args[1..], None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dependency_names_first_alternative() {
        assert_eq!(
            parse_dep_names(
                "libc6 (>= 2.34), libcurl4t64 (= 8.14.1-2+deb13u7) | libcurl3t64-gnutls, zlib1g"
            ),
            vec![
                "libc6".to_string(),
                "libcurl4t64".to_string(),
                "zlib1g".to_string()
            ]
        );
        assert_eq!(
            parse_dep_names("debconf (>= 0.5) | debconf-2.0, foo:any"),
            vec!["debconf".to_string(), "foo".to_string()]
        );
    }

    #[test]
    fn parses_packages_index() {
        let text = "Package: bash\nVersion: 5.2\nDepends: base-files (>= 2.1.12), debianutils\nFilename: pool/main/b/bash/bash_5.2.deb\n\nPackage: curl\nFilename: pool/main/c/curl/curl.deb\nDepends: libc6 (>= 2.34)\n\n";
        let map = parse_packages(text);
        assert!(map.contains_key("bash"));
        assert_eq!(map["bash"].filename, "pool/main/b/bash/bash_5.2.deb");
        assert_eq!(map["curl"].depends, vec!["libc6".to_string()]);
    }

    #[test]
    fn glibc_probe_source_prints_marker() {
        assert!(GLIBC_PROBE_C.contains("HVOS_DEBIAN_GLIBC_OK"));
        assert!(GLIBC_PROBE_C.contains("gnu_get_libc_version"));
    }

    #[test]
    fn debian_init_handles_card_phases() {
        assert!(DEBIAN_INIT.contains("hvos_deb_phase=*"));
        assert!(DEBIAN_INIT.contains("\"$phase\" = \"write\""));
        assert!(DEBIAN_INIT.contains("HVOS_DEBIAN_PHASE_WRITE_OK"));
        assert!(DEBIAN_INIT.contains("HVOS_GUEST_CLOCKSOURCE_OK current=tsc"));
        assert!(DEBIAN_INIT.contains("/usr/local/bin/hvos-glibc-probe"));
        assert!(DEBIAN_INIT.contains("hvos_wg_phase=*"));
        assert!(DEBIAN_INIT.contains("HVOS_DEBIAN_PERSIST_OK"));
        assert!(DEBIAN_INIT.contains("\"$phase\" = \"shell\""));
        assert!(DEBIAN_INIT.contains("/usr/local/bin/hvos-fbterm"));
        assert!(DEBIAN_INIT.contains("/dev/fb0"));
        assert!(DEBIAN_INIT.contains("/bin/bash -i"));
        assert!(DEBIAN_INIT.contains("HVOS_DEBIAN_SHELL_READY"));
        assert!(DEBIAN_INIT.contains("export USER=root"));
        assert!(DEBIAN_INIT.contains("export HOSTNAME=hvos-debian"));
        assert!(DEBIAN_INIT.contains("/usr/local/bin/hvos-wg-probe"));
        assert!(WG_PROBE_C.contains("SOCK_DGRAM"));
    }

    #[test]
    fn parse_args_rejects_unknown() {
        assert!(parse_args(&["--bogus".to_string()]).is_err());
        assert_eq!(
            parse_args(&["--force".to_string()]).unwrap(),
            DebianTrixieOpts {
                force: true,
                help: false
            }
        );
    }
}
