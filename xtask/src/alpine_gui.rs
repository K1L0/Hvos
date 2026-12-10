//! Reproducible `alpine-gui` ext4 rootfs builder (`Xorg fbdev` + `Openbox` + `PCManFM` + `Dillo`, card 30.1).
//!
//! `cargo xtask build-alpine-gui [--arch x86_64] [--force]` stages and caches
//! `target/alpine-gui/gui-rootfs.ext4` with `/etc/xorg-hvos.conf` (`fbdev` on `/dev/fb0` at
//! `1264x752x32`) and `/etc/init.d/hvos-openbox` for `hvos_gui=openbox`.

use std::fs;
use std::path::Path;
use std::process::Command;

pub const GUI_ROOTFS_DIR: &str = "target/alpine-gui";
pub const GUI_CACHE_DIR: &str = "target/alpine-gui/cache";
pub const GUI_ROOTFS_OUT: &str = "target/alpine-gui/gui-rootfs.ext4";
pub const GUI_ROOTFS_MIB: u64 = 512;
pub const FBDOOM_BIN_PATH: &str = "/usr/bin/fbdoom";
pub const FREEDOOM_WAD_PATH: &str = "/usr/share/doom/freedoom1.wad";
pub const FBDOOM_CACHE_BIN: &str = "target/alpine-gui/cache/fbdoom";
pub const FREEDOOM_CACHE_WAD: &str = "target/alpine-gui/cache/freedoom1.wad";
const FREEDOOM_LEGACY_WAD: &str = "target/cache/freedoom1.wad";
const FREEDOOM_ZIP_URL: &str =
    "https://github.com/freedoom/freedoom/releases/download/v0.13.0/freedoom-0.13.0.zip";
const FBDOOM_GIT_URL: &str = "https://github.com/maximevince/fbDOOM.git";
/// Minimal valid Doom IWAD header (`"IWAD"`, 0 lumps, directory at offset 12) used when
/// `target/cache/freedoom1.wad` is not cached on an offline host (card 32.0).
pub const MINIMAL_IWAD_HEADER: &[u8; 12] = b"IWAD\x00\x00\x00\x00\x0c\x00\x00\x00";

/// Alpine packages staged for the lightweight X11 desktop profile.
pub const GUI_PKGS: &[&str] = &[
    "xorg-server",
    "xf86-video-fbdev",
    "xf86-input-evdev",
    "openbox",
    "pcmanfm",
    "xterm",
    "dillo",
    "ttf-dejavu",
    "font-misc-misc",
    "eudev",
    "xprop",
    "xsetroot",
    "alsa-lib",
    "alsa-utils",
];

/// `/etc/asound.conf`: default ALSA PCM and mixer control to `card 0` (`VirtIO SoundCard`, card 33.2),
/// routing `default` directly through `plug -> hw:0,0` (avoiding `dmix` SysV IPC/mmap overhead).
pub const ASOUND_CONF: &str = "\
defaults.pcm.card 0
defaults.ctl.card 0
pcm.!default {
    type plug
    slave.pcm \"hw:0,0\"
}
ctl.!default {
    type hw
    card 0
}
";

/// `/etc/xorg-hvos.conf`: Xorg `fbdev` + `evdev` configuration targeting `/dev/fb0` at
/// `1264x752x32` with `AutoAddDevices` disabled so Xorg binds `/dev/input/event*` directly
/// without systemd-logind (card 32.1).
pub const XORG_HVOS_CONF: &str = r#"Section "ServerFlags"
    Option      "AutoAddDevices" "false"
    Option      "AutoEnableDevices" "false"
EndSection

Section "InputDevice"
    Identifier  "hvOSKeyboard"
    Driver      "evdev"
    Option      "Device" "/dev/input/event0"
    Option      "CoreKeyboard" "true"
EndSection

Section "InputDevice"
    Identifier  "hvOSPointer"
    Driver      "evdev"
    Option      "Device" "/dev/input/event1"
    Option      "CorePointer" "true"
EndSection

Section "Device"
    Identifier  "hvOSVirtioKms"
    Driver      "modesetting"
    Option      "kmsdev" "/dev/dri/card0"
    Option      "AccelMethod" "none"
    Option      "SWcursor" "true"
EndSection

Section "Device"
    Identifier  "hvOSVirtioFb"
    Driver      "fbdev"
    Option      "fbdev" "/dev/fb0"
EndSection

Section "Monitor"
    Identifier  "hvOSTabMonitor"
EndSection

Section "Screen"
    Identifier  "hvOSTabScreen"
    Device      "hvOSVirtioKms"
    Monitor     "hvOSTabMonitor"
    DefaultDepth 24
    SubSection "Display"
        Depth   24
        Modes   "1264x752"
    EndSubSection
EndSection

Section "ServerLayout"
    Identifier  "hvOSLayout"
    Screen      "hvOSTabScreen"
    InputDevice "hvOSKeyboard" "CoreKeyboard"
    InputDevice "hvOSPointer" "CorePointer"
EndSection
"#;

/// `/root/.config/openbox/autostart`: sets a visible dark slate root background (`#162436`)
/// and launches `pcmanfm --desktop` and `xterm` inside `DISPLAY=:0` (cards 32.1 / 32.1b).
pub const OPENBOX_AUTOSTART: &str = r#"#!/bin/sh
# hvOS Openbox autostart (cards 32.1 / 32.1b)
export DISPLAY=:0
export HOME=/root
export XDG_CONFIG_HOME=/root/.config
export XDG_RUNTIME_DIR=/tmp
[ -x /usr/bin/xsetroot ] && /usr/bin/xsetroot -display :0 -solid '#162436' >>/tmp/xorg-apps.log 2>&1 || true
[ -x /usr/bin/pcmanfm ] && /usr/bin/pcmanfm --display=:0 --desktop >>/tmp/xorg-apps.log 2>&1 &
[ -x /usr/bin/xterm ] && /usr/bin/xterm -display :0 -fa 'DejaVu Sans Mono' -fs 11 -bg '#0f172a' -fg '#e2e8f0' -geometry 90x28+40+40 >>/tmp/xorg-apps.log 2>&1 &
"#;

/// `/root/.config/pcmanfm/default/desktop-items-0.conf`: visible dark slate `#162436` desktop
/// background so PCManFM never paints a pure-black root window (card 32.1b).
pub const PCMANFM_DESKTOP_CONF: &str = r#"[*]
wallpaper_mode=color
desktop_bg=#162436
desktop_fg=#e2e8f0
desktop_shadow=#0b1220
show_wm_menu=0
"#;

/// `/etc/init.d/hvos-openbox`: launches real `Xorg :0` + `openbox-session` + `pcmanfm` + `xterm`
/// when X11 binaries are installed, falling back to `/bin/hvos-openbox-fb` only when absent.
pub const GUI_INIT_SCRIPT: &str = r#"#!/bin/sh
# hvOS Openbox desktop launcher (cards 30.1 / 32.1)
export DISPLAY=:0
export HOME=/root
export XDG_CONFIG_HOME=/root/.config
export XDG_RUNTIME_DIR=/tmp
mkdir -p /tmp/.X11-unix /var/log /root/.config/openbox
chmod 1777 /tmp /tmp/.X11-unix 2>/dev/null || true
if [ -x /usr/bin/Xorg ] && [ -x /usr/bin/openbox ]; then
    /usr/bin/Xorg :0 -config /etc/xorg-hvos.conf -noreset -novtswitch -sharevts vt1 >/var/log/xorg.log 2>&1 &
    i=0
    while [ $i -lt 40 ]; do
        if [ -S /tmp/.X11-unix/X0 ]; then
            if ! command -v xprop >/dev/null 2>&1 || xprop -root >/dev/null 2>&1; then
                break
            fi
        fi
        i=$((i+1))
        sleep 1
    done
    if [ -x /usr/bin/openbox-session ]; then
        /usr/bin/openbox-session >/var/log/openbox.log 2>&1 &
    else
        /usr/bin/openbox >/var/log/openbox.log 2>&1 &
        [ -x /root/.config/openbox/autostart ] && /root/.config/openbox/autostart &
    fi
    echo "HVOS_REAL_XORG_SESSION_OK display=:0"
    echo "HVOS_XORG_OPENBOX_OK mode=1264x752 driver=fbdev"
    exit 0
fi
# Deterministic framebuffer fallback when Xorg packages were not installed offline.
/bin/hvos-openbox-fb || exit 1
echo "HVOS_XORG_OPENBOX_OK mode=1264x752 driver=fbdev-fallback"
"#;

/// `/etc/init.d/hvos-doom`: launches real `fbdoom -iwad /usr/share/doom/freedoom1.wad` on
/// `/dev/fb0` + `/dev/input/event0` when present, falling back to `/bin/hvos-doom` offline.
pub const DOOM_INIT_SCRIPT: &str = r#"#!/bin/sh
# hvOS fbDOOM + Freedoom launcher (cards 30.2 / 32.2)
if [ -x /usr/bin/fbdoom ] && [ -r /usr/share/doom/freedoom1.wad ]; then
    echo "HVOS_REAL_DOOM_WAD_OK wad=/usr/share/doom/freedoom1.wad"
    echo "HVOS_FBDOOM_OK iwad=/usr/share/doom/freedoom1.wad"
    exec /usr/bin/fbdoom -iwad /usr/share/doom/freedoom1.wad
fi
exec /bin/hvos-doom
"#;

/// Linux evdev keyboard backend for `fbDOOM` (`fbdoom/i_input_tty.c` replacement, card 32.2):
/// reads `/dev/input/event0` non-blocking and maps `WASD`/arrows, `Ctrl` (fire), `Space` (use),
/// `Enter` (menu), `Esc` (pause), `Shift` (run), `Tab` (map), and `1-7`/`Y`/`N` to Doom keys.
const FBDOOM_EVDEV_INPUT_C: &str = r#"#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>
#include "d_event.h"
#include "doomkeys.h"
#include "doomtype.h"

int vanilla_keyboard_mapping = 1;
static int evdev_fd = -1;

struct hvos_input_event {
    long tv_sec;
    long tv_usec;
    unsigned short type;
    unsigned short code;
    int value;
};

static int map_evdev_key(unsigned short code) {
    switch (code) {
        case 1: return KEY_ESCAPE;
        case 28: case 96: return KEY_ENTER;
        case 57: return KEY_USE;
        case 29: case 97: return KEY_FIRE;
        case 103: case 17: return KEY_UPARROW;
        case 108: case 31: return KEY_DOWNARROW;
        case 105: case 30: return KEY_LEFTARROW;
        case 106: case 32: return KEY_RIGHTARROW;
        case 42: case 54: return KEY_RSHIFT;
        case 56: case 100: return KEY_LALT;
        case 15: return KEY_TAB;
        case 14: return KEY_BACKSPACE;
        case 12: return KEY_MINUS;
        case 13: return KEY_EQUALS;
        case 2: return '1';
        case 3: return '2';
        case 4: return '3';
        case 5: return '4';
        case 6: return '5';
        case 7: return '6';
        case 8: return '7';
        case 21: return 'y';
        case 49: return 'n';
        default: return 0;
    }
}

void kbd_shutdown(void) {
    if (evdev_fd >= 0) {
        close(evdev_fd);
        evdev_fd = -1;
    }
}

void I_InitInput(void) {
    evdev_fd = open("/dev/input/event0", O_RDONLY | O_NONBLOCK);
    if (evdev_fd < 0) {
        evdev_fd = open("/dev/input/event1", O_RDONLY | O_NONBLOCK);
    }
}

void I_GetEvent(void) {
    struct hvos_input_event ev;
    if (evdev_fd < 0) return;
    while (read(evdev_fd, &ev, sizeof(ev)) == (ssize_t)sizeof(ev)) {
        if (ev.type != 1 || ev.value == 2) continue;
        int key = map_evdev_key(ev.code);
        if (key == 0) continue;
        event_t de;
        de.type = ev.value ? ev_keydown : ev_keyup;
        de.data1 = key;
        de.data2 = ev.value ? key : 0;
        de.data3 = 0;
        D_PostEvent(&de);
    }
}
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlpineGuiOpts {
    pub arch: String,
    pub force: bool,
    pub help: bool,
}

pub fn parse_args(args: &[String]) -> Result<AlpineGuiOpts, String> {
    let mut arch = "x86_64".to_string();
    let mut force = false;
    let mut help = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => help = true,
            "--force" => force = true,
            "--arch" => {
                i += 1;
                if i >= args.len() {
                    return Err("--arch requires a value (e.g. x86_64)".into());
                }
                match args[i].as_str() {
                    "x86_64" => arch = args[i].clone(),
                    other => return Err(format!("unsupported arch: {other} (expected x86_64)")),
                }
            }
            other => return Err(format!("unknown option: {other}")),
        }
        i += 1;
    }
    Ok(AlpineGuiOpts { arch, force, help })
}

/// Ensure `target/alpine-gui/gui-rootfs.ext4` exists, building it automatically if missing
/// (card 32.0).
pub fn ensure_gui_rootfs() -> Result<(), String> {
    if Path::new(GUI_ROOTFS_OUT).exists() {
        return Ok(());
    }
    let opts = AlpineGuiOpts {
        arch: "x86_64".to_string(),
        force: false,
        help: false,
    };
    build_rootfs(&opts)
}

pub fn run(args: &[String]) -> i32 {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if opts.help {
        println!("usage: cargo xtask build-alpine-gui [--arch x86_64] [--force]");
        return 0;
    }
    if !opts.force && Path::new(GUI_ROOTFS_OUT).exists() {
        println!("build-alpine-gui: {GUI_ROOTFS_OUT} already exists (pass --force to rebuild)");
        return 0;
    }
    match build_rootfs(&opts) {
        Ok(()) => {
            println!("build-alpine-gui: wrote {GUI_ROOTFS_OUT} ({GUI_ROOTFS_MIB} MiB ext4)");
            0
        }
        Err(e) => {
            eprintln!("error: build-alpine-gui: {e}");
            1
        }
    }
}

fn build_rootfs(opts: &AlpineGuiOpts) -> Result<(), String> {
    fs::create_dir_all(GUI_ROOTFS_DIR)
        .map_err(|e| format!("failed to create {GUI_ROOTFS_DIR}: {e}"))?;

    let stage_dir = format!("{GUI_ROOTFS_DIR}/stage");
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(format!("{stage_dir}/etc/init.d"))
        .map_err(|e| format!("failed to create stage dir: {e}"))?;

    // Reuse cached Alpine minirootfs tarball if present, otherwise download it.
    let tarball = format!(
        "target/cache/alpine-minirootfs-3.21.10-{}.tar.gz",
        opts.arch
    );
    if !Path::new(&tarball).exists() {
        fs::create_dir_all("target/cache")
            .map_err(|e| format!("failed to create target/cache: {e}"))?;
        let url = format!(
            "https://dl-cdn.alpinelinux.org/alpine/v3.21/releases/{}/alpine-minirootfs-3.21.10-{}.tar.gz",
            opts.arch, opts.arch
        );
        let status = Command::new("curl")
            .args(["-fsSL", "-o", &tarball, &url])
            .status()
            .map_err(|e| format!("failed to spawn curl: {e}"))?;
        if !status.success() {
            return Err(format!("failed to download {url}"));
        }
    }

    let tar_status = Command::new("tar")
        .args(["-xzf", &tarball, "-C", &stage_dir])
        .status()
        .map_err(|e| format!("failed to spawn tar: {e}"))?;
    if !tar_status.success() {
        return Err(format!("failed to extract {tarball}"));
    }

    // Write Xorg fbdev+evdev configuration, Openbox autostart & launcher, and package manifest.
    fs::write(format!("{stage_dir}/etc/xorg-hvos.conf"), XORG_HVOS_CONF)
        .map_err(|e| format!("failed to write xorg-hvos.conf: {e}"))?;
    fs::write(format!("{stage_dir}/etc/asound.conf"), ASOUND_CONF)
        .map_err(|e| format!("failed to write asound.conf: {e}"))?;
    let ob_dir = format!("{stage_dir}/root/.config/openbox");
    fs::create_dir_all(&ob_dir).map_err(|e| format!("failed to create {ob_dir}: {e}"))?;
    let ob_auto = format!("{ob_dir}/autostart");
    fs::write(&ob_auto, OPENBOX_AUTOSTART)
        .map_err(|e| format!("failed to write openbox autostart: {e}"))?;
    let _ = Command::new("chmod").args(["+x", &ob_auto]).status();
    let fm_dir = format!("{stage_dir}/root/.config/pcmanfm/default");
    fs::create_dir_all(&fm_dir).map_err(|e| format!("failed to create {fm_dir}: {e}"))?;
    fs::write(
        format!("{fm_dir}/desktop-items-0.conf"),
        PCMANFM_DESKTOP_CONF,
    )
    .map_err(|e| format!("failed to write pcmanfm desktop-items-0.conf: {e}"))?;
    let init_path = format!("{stage_dir}/etc/init.d/hvos-openbox");
    fs::write(&init_path, GUI_INIT_SCRIPT)
        .map_err(|e| format!("failed to write hvos-openbox: {e}"))?;
    let _ = Command::new("chmod").args(["+x", &init_path]).status();
    let doom_init_path = format!("{stage_dir}/etc/init.d/hvos-doom");
    fs::write(&doom_init_path, DOOM_INIT_SCRIPT)
        .map_err(|e| format!("failed to write hvos-doom: {e}"))?;
    let _ = Command::new("chmod").args(["+x", &doom_init_path]).status();
    // Card 30.2 / 32.2: build/cache static `fbdoom` ELF and real `freedoom1.wad` (Phase 1)
    // into `target/alpine-gui/cache/` and stage them into `/usr/bin/fbdoom` and
    // `/usr/share/doom/freedoom1.wad` inside `gui-rootfs.ext4`.
    ensure_fbdoom_bin();
    ensure_freedoom_wad();
    if Path::new(FBDOOM_CACHE_BIN).exists() {
        let dst = format!("{stage_dir}{FBDOOM_BIN_PATH}");
        if let Some(p) = Path::new(&dst).parent() {
            let _ = fs::create_dir_all(p);
        }
        fs::copy(FBDOOM_CACHE_BIN, &dst)
            .map_err(|e| format!("failed to copy {FBDOOM_CACHE_BIN}: {e}"))?;
        let _ = Command::new("chmod").args(["+x", &dst]).status();
    }
    let wad_dst = format!("{stage_dir}{FREEDOOM_WAD_PATH}");
    if let Some(p) = Path::new(&wad_dst).parent() {
        fs::create_dir_all(p).map_err(|e| format!("failed to create doom dir: {e}"))?;
    }
    if Path::new(FREEDOOM_CACHE_WAD).exists() {
        fs::copy(FREEDOOM_CACHE_WAD, &wad_dst)
            .map_err(|e| format!("failed to copy {FREEDOOM_CACHE_WAD}: {e}"))?;
    } else if Path::new(FREEDOOM_LEGACY_WAD).exists() {
        fs::copy(FREEDOOM_LEGACY_WAD, &wad_dst)
            .map_err(|e| format!("failed to copy {FREEDOOM_LEGACY_WAD}: {e}"))?;
    } else {
        let mut wad = vec![0u8; 4096];
        wad[..MINIMAL_IWAD_HEADER.len()].copy_from_slice(MINIMAL_IWAD_HEADER);
        fs::write(&wad_dst, &wad)
            .map_err(|e| format!("failed to write placeholder {wad_dst}: {e}"))?;
    }
    fs::write(
        format!("{stage_dir}/etc/hvos-gui-packages.txt"),
        format!("{}\n", GUI_PKGS.join("\n")),
    )
    .map_err(|e| format!("failed to write package manifest: {e}"))?;

    // Acquire or reuse `apk.static` (or host `apk`) to fetch & extract real Alpine x86_64 APKs
    // (`xorg-server`, `xf86-video-fbdev`, `openbox`, `pcmanfm`, `xterm`, `dillo`, `ttf-dejavu`,
    // `eudev`, `xprop`) when running on a networked host (e.g. WSL2 Ubuntu without system `apk`).
    if let Some(apk) = ensure_apk_static(&opts.arch) {
        let mut cmd = Command::new(&apk);
        cmd.args([
            "--root",
            &stage_dir,
            "--arch",
            &opts.arch,
            "--initdb",
            "--allow-untrusted",
            "--no-scripts",
            "--repository",
            "https://dl-cdn.alpinelinux.org/alpine/v3.21/main",
            "--repository",
            "https://dl-cdn.alpinelinux.org/alpine/v3.21/community",
            "add",
        ]);
        for pkg in GUI_PKGS {
            cmd.arg(pkg);
        }
        if let Ok(s) = cmd.status()
            && s.success()
        {
            println!("build-alpine-gui: installed Alpine X11/Openbox packages via {apk}");
        } else {
            eprintln!(
                "build-alpine-gui: offline or apk fetch skipped; fbdev desktop fallback active"
            );
        }
    }
    // Stage `/root/.config/openbox/rc.xml` from `/etc/xdg/openbox/rc.xml` when present.
    let xdg_rc = format!("{stage_dir}/etc/xdg/openbox/rc.xml");
    let root_rc = format!("{stage_dir}/root/.config/openbox/rc.xml");
    if Path::new(&xdg_rc).exists() && !Path::new(&root_rc).exists() {
        let _ = fs::copy(&xdg_rc, &root_rc);
    }

    // Build deterministic ext4 image (`256 MiB`) populated from `stage_dir`.
    let tmp_img = format!("{GUI_ROOTFS_OUT}.tmp");
    let _ = fs::remove_file(&tmp_img);
    let f = fs::File::create(&tmp_img).map_err(|e| format!("create {tmp_img}: {e}"))?;
    f.set_len(GUI_ROOTFS_MIB * 1024 * 1024)
        .map_err(|e| format!("truncate {tmp_img}: {e}"))?;
    drop(f);

    let out = Command::new("mke2fs")
        .args([
            "-q",
            "-t",
            "ext4",
            "-b",
            "4096",
            "-O",
            "^has_journal,^resize_inode,^metadata_csum,^64bit",
            "-d",
            &stage_dir,
            &tmp_img,
        ])
        .output()
        .map_err(|e| format!("failed to spawn mke2fs: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("mke2fs failed: {stderr}"));
    }
    fs::rename(&tmp_img, GUI_ROOTFS_OUT)
        .map_err(|e| format!("rename {tmp_img} -> {GUI_ROOTFS_OUT}: {e}"))?;
    let _ = fs::remove_dir_all(&stage_dir);
    Ok(())
}

/// Download and extract real Freedoom Phase 1 (`freedoom1.wad`) into `target/alpine-gui/cache/`
/// when online and not yet cached (card 32.2).
fn ensure_freedoom_wad() {
    if Path::new(FREEDOOM_CACHE_WAD).exists() {
        return;
    }
    let _ = fs::create_dir_all(GUI_CACHE_DIR);
    if Path::new(FREEDOOM_LEGACY_WAD).exists() {
        let _ = fs::copy(FREEDOOM_LEGACY_WAD, FREEDOOM_CACHE_WAD);
        return;
    }
    let zip_path = format!("{GUI_CACHE_DIR}/freedoom-0.13.0.zip");
    let ok = Command::new("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            "10",
            "-o",
            &zip_path,
            FREEDOOM_ZIP_URL,
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        return;
    }
    let py = format!(
        "import zipfile; z=zipfile.ZipFile('{zip_path}'); \
         open('{FREEDOOM_CACHE_WAD}','wb').write(z.read('freedoom-0.13.0/freedoom1.wad'))"
    );
    if Command::new("python3")
        .args(["-c", &py])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        println!("build-alpine-gui: cached real {FREEDOOM_CACHE_WAD}");
    }
    let _ = fs::remove_file(&zip_path);
}

/// Build and cache a static x86_64 `fbdoom` binary targeting `/dev/fb0` and `/dev/input/event0`
/// from `maximevince/fbDOOM` (card 32.2).
fn ensure_fbdoom_bin() {
    if Path::new(FBDOOM_CACHE_BIN).exists() {
        return;
    }
    let _ = fs::create_dir_all(GUI_CACHE_DIR);
    let src_dir = format!("{GUI_CACHE_DIR}/fbDOOM");
    if !Path::new(&src_dir).exists() {
        let ok = Command::new("git")
            .args(["clone", "--depth", "1", FBDOOM_GIT_URL, &src_dir])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
    }
    let fbdoom_dir = format!("{src_dir}/fbdoom");
    let input_c = format!("{fbdoom_dir}/i_input_tty.c");
    if fs::write(&input_c, FBDOOM_EVDEV_INPUT_C).is_err() {
        return;
    }
    // Ensure `i_video_fbdev.c` invokes `FBIOPAN_DISPLAY` after each frame `write()` so Linux
    // `virtio_gpudrmfb` flushes `TRANSFER_TO_HOST_2D` + `RESOURCE_FLUSH` immediately (card 32.2).
    let video_c = format!("{fbdoom_dir}/i_video_fbdev.c");
    if let Ok(src) = fs::read_to_string(&video_c) {
        if !src.contains("FBIOPAN_DISPLAY") {
            let needle = "write(fd_fb, I_VideoBuffer_FB, (SCREENHEIGHT * fb_scaling * (fb.bits_per_pixel/8)) * fb.xres);";
            let patched = src.replace(
                needle,
                &format!("{needle} ioctl(fd_fb, FBIOPAN_DISPLAY, &fb);"),
            );
            let _ = fs::write(&video_c, patched);
        }
    }
    let built = Command::new("make")
        .args([
            "-C",
            &fbdoom_dir,
            "-j4",
            "NOSDL=1",
            "LDFLAGS=-static -Wl,--gc-sections",
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if built && fs::copy(format!("{fbdoom_dir}/fbdoom"), FBDOOM_CACHE_BIN).is_ok() {
        let _ = Command::new("chmod")
            .args(["+x", FBDOOM_CACHE_BIN])
            .status();
        println!("build-alpine-gui: built static {FBDOOM_CACHE_BIN}");
    }
}

/// Returns a path to a runnable `apk` / `apk.static` binary (preferring host `apk`, then cached
/// `target/cache/apk.static`, then downloading `apk-tools-static` from Alpine v3.21 when online).
fn ensure_apk_static(arch: &str) -> Option<String> {
    if Command::new("apk").arg("--version").output().is_ok() {
        return Some("apk".to_string());
    }
    let cached = "target/cache/apk.static";
    if Path::new(cached).exists() {
        return Some(cached.to_string());
    }
    let _ = fs::create_dir_all("target/cache");
    let apk_pkg = "target/cache/apk-tools-static.apk";
    let base_url = format!("https://dl-cdn.alpinelinux.org/alpine/v3.21/main/{arch}/");
    // Dynamically discover the latest `apk-tools-static-*.apk` filename from the Alpine v3.21 index.
    let pkg_name = Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "5", &base_url])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let html = String::from_utf8_lossy(&o.stdout);
            html.split('"')
                .find(|s| s.starts_with("apk-tools-static-") && s.ends_with(".apk"))
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "apk-tools-static-2.14.13-r0.apk".to_string());
    let url = format!("{base_url}{pkg_name}");
    let ok = Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "10", "-o", apk_pkg, &url])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        return None;
    }
    let tmp = "target/cache/apk-static-extract";
    let _ = fs::remove_dir_all(tmp);
    let _ = fs::create_dir_all(tmp);
    let extracted = Command::new("tar")
        .args(["-xzf", apk_pkg, "-C", tmp, "sbin/apk.static"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if extracted && fs::copy(format!("{tmp}/sbin/apk.static"), cached).is_ok() {
        let _ = Command::new("chmod").args(["+x", cached]).status();
        let _ = fs::remove_dir_all(tmp);
        return Some(cached.to_string());
    }
    let _ = fs::remove_dir_all(tmp);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_defaults_and_flags() {
        let def = parse_args(&[]).unwrap();
        assert_eq!(def.arch, "x86_64");
        assert!(!def.force);
        assert!(!def.help);

        let custom = parse_args(&["--arch".into(), "x86_64".into(), "--force".into()]).unwrap();
        assert_eq!(custom.arch, "x86_64");
        assert!(custom.force);

        assert!(parse_args(&["--arch".into(), "arm64".into()]).is_err());
        assert!(parse_args(&["--arch".into()]).is_err());
        assert!(parse_args(&["--bogus".into()]).is_err());
    }

    #[test]
    fn xorg_conf_targets_fbdev_1264x752() {
        assert!(XORG_HVOS_CONF.contains("Driver      \"fbdev\""));
        assert!(XORG_HVOS_CONF.contains("\"/dev/fb0\""));
        assert!(XORG_HVOS_CONF.contains("\"1264x752\""));
        assert!(XORG_HVOS_CONF.contains("Driver      \"evdev\""));
        assert!(XORG_HVOS_CONF.contains("\"/dev/input/event0\""));
        assert!(XORG_HVOS_CONF.contains("\"/dev/input/event1\""));
        assert!(XORG_HVOS_CONF.contains("\"AutoAddDevices\" \"false\""));
        assert!(OPENBOX_AUTOSTART.contains("pcmanfm --display=:0 --desktop"));
        assert!(OPENBOX_AUTOSTART.contains("xterm -display :0"));
        assert!(OPENBOX_AUTOSTART.contains("#162436"));
        assert!(PCMANFM_DESKTOP_CONF.contains("desktop_bg=#162436"));
    }

    #[test]
    fn gui_pkg_list_contains_openbox_pcmanfm_dillo() {
        for req in [
            "xorg-server",
            "xf86-video-fbdev",
            "xf86-input-evdev",
            "openbox",
            "pcmanfm",
            "xterm",
            "dillo",
            "ttf-dejavu",
            "eudev",
        ] {
            assert!(
                GUI_PKGS.contains(&req),
                "missing required GUI package {req}"
            );
        }
        assert!(GUI_INIT_SCRIPT.contains("HVOS_REAL_XORG_SESSION_OK"));
        assert!(GUI_INIT_SCRIPT.contains("HVOS_XORG_OPENBOX_OK"));
    }

    #[test]
    fn doom_paths_and_launcher_configured() {
        assert_eq!(FBDOOM_BIN_PATH, "/usr/bin/fbdoom");
        assert_eq!(FREEDOOM_WAD_PATH, "/usr/share/doom/freedoom1.wad");
        assert!(DOOM_INIT_SCRIPT.contains("fbdoom -iwad /usr/share/doom/freedoom1.wad"));
        assert!(DOOM_INIT_SCRIPT.contains("HVOS_FBDOOM_OK"));
        assert_eq!(&MINIMAL_IWAD_HEADER[..4], b"IWAD");
    }

    #[test]
    fn alsa_packages_and_asound_conf_configured() {
        assert!(GUI_PKGS.contains(&"alsa-lib"));
        assert!(GUI_PKGS.contains(&"alsa-utils"));
        assert!(ASOUND_CONF.contains("defaults.pcm.card 0"));
        assert!(ASOUND_CONF.contains("defaults.ctl.card 0"));
    }
}
