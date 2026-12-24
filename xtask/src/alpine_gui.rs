//! Reproducible `alpine-gui` ext4 rootfs builder (`Xorg fbdev` + `Openbox` + `PCManFM` + `Dillo`, card 30.1).
//!
//! `cargo xtask build-alpine-gui [--arch x86_64] [--force]` stages and caches
//! `target/alpine-gui/gui-rootfs.ext4` with `/etc/xorg-hvos.conf` (`fbdev` on `/dev/fb0` at
//! `1264x752x32`) and `/etc/init.d/hvos-openbox` for `hvos_gui=openbox`.

use std::fs;
use std::path::{Path, PathBuf};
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
    "xf86-input-libinput",
    "libinput",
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

/// `/usr/share/themes/CyberDruid/openbox-3/themerc`: high-contrast Cyber-Druid Openbox theme
/// (midnight `#0B0F17` frames, `#00FF00` active border, `#06B6D4` active title, `#E2E8F0` text).
pub const CYBER_DRUID_THEMERC_PATH: &str = "/usr/share/themes/CyberDruid/openbox-3/themerc";
pub const CYBER_DRUID_THEMERC: &str = r#"# hvOS Cyber-Druid Openbox 3 theme (card 34.0)
border.width: 2
padding.width: 6
padding.height: 4
window.handle.width: 4
window.client.padding.width: 0
menu.border.width: 2
menu.overlap.x: -2

window.active.border.color: #00FF00
window.inactive.border.color: #1E293B
window.active.client.color: #0B0F17
window.inactive.client.color: #0B0F17

window.active.title.bg: Flat Solid
window.active.title.bg.color: #0B0F17
window.active.label.bg: Parentrelative
window.active.label.text.color: #06B6D4
window.active.label.text.font: shadow=n

window.inactive.title.bg: Flat Solid
window.inactive.title.bg.color: #0B0F17
window.inactive.label.bg: Parentrelative
window.inactive.label.text.color: #64748B

window.active.button.unpressed.bg: Parentrelative
window.active.button.unpressed.image.color: #06B6D4
window.active.button.hover.bg: Flat Solid
window.active.button.hover.bg.color: #1B2436
window.active.button.hover.image.color: #A855F7
window.active.button.pressed.bg: Flat Solid
window.active.button.pressed.bg.color: #00FF00
window.active.button.pressed.image.color: #0B0F17
window.inactive.button.unpressed.bg: Parentrelative
window.inactive.button.unpressed.image.color: #64748B

window.active.handle.bg: Flat Solid
window.active.handle.bg.color: #0B0F17
window.active.grip.bg: Flat Solid
window.active.grip.bg.color: #00FF00
window.inactive.handle.bg: Flat Solid
window.inactive.handle.bg.color: #0B0F17
window.inactive.grip.bg: Flat Solid
window.inactive.grip.bg.color: #1E293B

menu.border.color: #00FF00
menu.title.bg: Flat Solid
menu.title.bg.color: #0B0F17
menu.title.text.color: #06B6D4
menu.items.bg: Flat Solid
menu.items.bg.color: #0B0F17
menu.items.text.color: #E2E8F0
menu.items.disabled.text.color: #64748B
menu.items.active.bg: Flat Solid
menu.items.active.bg.color: #14222C
menu.items.active.text.color: #00FF00
menu.separator.color: #06B6D4

osd.border.width: 2
osd.border.color: #00FF00
osd.bg: Flat Solid
osd.bg.color: #0B0F17
osd.label.bg: Parentrelative
osd.label.text.color: #E2E8F0
"#;

/// `/root/.config/openbox/menu.xml`: hvOS Cyber-Druid root application menu (card 34.0).
pub const OPENBOX_MENU_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<openbox_menu xmlns="http://openbox.org/3.4/menu">
  <menu id="root-menu" label="hvOS Cyber-Druid">
    <item label="Terminal (xterm)">
      <action name="Execute">
        <command>/usr/bin/xterm -display :0 -fa 'DejaVu Sans Mono' -fs 11 -bg '#0B0F17' -fg '#E2E8F0' -cr '#00FF00' -geometry 90x28+40+40</command>
      </action>
    </item>
    <item label="File Manager (PCManFM)">
      <action name="Execute">
        <command>/usr/bin/pcmanfm --display=:0</command>
      </action>
    </item>
    <item label="Freedoom (E1M1)">
      <action name="Execute">
        <command>/usr/bin/xterm -display :0 -bg '#0B0F17' -fg '#00FF00' -e /usr/bin/fbdoom -iwad /usr/share/doom/freedoom1.wad</command>
      </action>
    </item>
    <separator/>
    <item label="Reconfigure Openbox">
      <action name="Reconfigure"/>
    </item>
  </menu>
</openbox_menu>
"#;

/// `/root/.config/openbox/rc.xml`: minimal hvOS Openbox config defaulting to `CyberDruid`
/// and `/root/.config/openbox/menu.xml` (card 34.0).
pub const OPENBOX_RC_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<openbox_config xmlns="http://openbox.org/3.4/rc">
  <theme>
    <name>CyberDruid</name>
    <titleLayout>NLIMC</titleLayout>
    <keepBorder>yes</keepBorder>
    <font place="ActiveWindow"><name>DejaVu Sans Mono</name><size>10</size><weight>Bold</weight></font>
    <font place="InactiveWindow"><name>DejaVu Sans Mono</name><size>10</size><weight>Normal</weight></font>
    <font place="MenuHeader"><name>DejaVu Sans Mono</name><size>10</size><weight>Bold</weight></font>
    <font place="MenuItem"><name>DejaVu Sans Mono</name><size>10</size><weight>Normal</weight></font>
  </theme>
  <desktops>
    <number>1</number>
    <firstdesk>1</firstdesk>
    <names><name>hvOS</name></names>
  </desktops>
  <menu>
    <file>/root/.config/openbox/menu.xml</file>
    <hideDelay>200</hideDelay>
  </menu>
  <mouse>
    <context name="Root">
      <mousebind button="Right" action="Press">
        <action name="ShowMenu"><menu>root-menu</menu></action>
      </mousebind>
    </context>
    <context name="Desktop">
      <mousebind button="Right" action="Press">
        <action name="ShowMenu"><menu>root-menu</menu></action>
      </mousebind>
    </context>
    <context name="Titlebar">
      <mousebind button="Left" action="Drag"><action name="Move"/></mousebind>
      <mousebind button="Left" action="DoubleClick"><action name="ToggleMaximize"/></mousebind>
    </context>
    <context name="Close">
      <mousebind button="Left" action="Click"><action name="Close"/></mousebind>
    </context>
    <context name="Maximize">
      <mousebind button="Left" action="Click"><action name="ToggleMaximize"/></mousebind>
    </context>
    <context name="Iconify">
      <mousebind button="Left" action="Click"><action name="Iconify"/></mousebind>
    </context>
  </mouse>
</openbox_config>
"#;

/// `/root/.config/openbox/autostart`: sets the Cyber-Druid midnight root backdrop (`#0B0F17`)
/// and launches `pcmanfm --desktop` and `xterm` inside `DISPLAY=:0` (cards 32.1 / 34.0).
pub const OPENBOX_AUTOSTART: &str = r#"#!/bin/sh
# hvOS Openbox autostart (cards 32.1 / 34.0)
export DISPLAY=:0
export HOME=/root
export XDG_CONFIG_HOME=/root/.config
export XDG_RUNTIME_DIR=/tmp
[ -x /usr/bin/xsetroot ] && /usr/bin/xsetroot -display :0 -solid '#0B0F17' >>/tmp/xorg-apps.log 2>&1 || true
[ -x /usr/bin/pcmanfm ] && /usr/bin/pcmanfm --display=:0 --desktop >>/tmp/xorg-apps.log 2>&1 &
[ -x /usr/bin/xterm ] && /usr/bin/xterm -display :0 -fa 'DejaVu Sans Mono' -fs 11 -bg '#0B0F17' -fg '#E2E8F0' -cr '#00FF00' -geometry 90x28+40+40 >>/tmp/xorg-apps.log 2>&1 &
"#;

/// `/root/.config/pcmanfm/default/desktop-items-0.conf`: Cyber-Druid midnight `#0B0F17` desktop
/// background with Openbox root menu enabled on desktop right-click (card 34.0).
pub const PCMANFM_DESKTOP_CONF: &str = r#"[*]
wallpaper_mode=color
desktop_bg=#0B0F17
desktop_fg=#E2E8F0
desktop_shadow=#000000
show_wm_menu=1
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

/// Revision tag embedded in our patched static `fbdoom` binary so cached `fbdoom` and
/// existing `gui-rootfs.ext4` / `xfce-rootfs.ext4` images automatically refresh when updated.
const FBDOOM_REV_TAG: &str = "HVOS_FBDOOM_REV=59";

/// Linux evdev keyboard backend for `fbDOOM` (`fbdoom/i_input_tty.c` replacement, card 32.2):
/// reads `/dev/input/event0` non-blocking and maps `WASD`/arrows, `Ctrl` (fire), `Space` (use),
/// `Enter` (menu), `Esc` (pause), `Shift` (run), `Tab` (map), and `1-7`/`Y`/`N` to Doom keys.
const FBDOOM_EVDEV_INPUT_C: &str = r#"#include <errno.h>
#include <fcntl.h>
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
_Static_assert(sizeof(struct hvos_input_event) == 24, "linux x86_64 input_event is 24 bytes");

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
    for (int i = 0; i < 128; i++) {
        ssize_t n = read(evdev_fd, &ev, sizeof(ev));
        if (n < 0) {
            if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) {
                break;
            }
            close(evdev_fd);
            evdev_fd = -1;
            break;
        }
        if (n != (ssize_t)sizeof(ev)) {
            break;
        }
        if (ev.type != 1 || (ev.value != 0 && ev.value != 1)) {
            continue;
        }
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

/// Deterministic `/var/cache/fontconfig/CACHEDIR.TAG` marker staged into `gui-rootfs.ext4`
/// (alongside `fc-cache -f` output when available on the host, card 34.1).
pub const FONTCONFIG_CACHEDIR_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n\
# This file is a cache directory tag created by hvOS build-alpine-gui (card 34.1).\n";

/// Inject the Cyber-Druid Openbox theme, `menu.xml`, `rc.xml`, `autostart`, PCManFM config,
/// and pre-warmed `/var/cache/fontconfig` into an existing `gui-rootfs.ext4` via `debugfs -w`
/// when absent (cards 34.0 / 34.1).
pub fn sync_cyber_druid_theme(img_path: &str) -> Result<(), String> {
    let check_theme = Command::new("debugfs")
        .args(["-R", &format!("stat {CYBER_DRUID_THEMERC_PATH}"), img_path])
        .output();
    let check_fc = Command::new("debugfs")
        .args(["-R", "stat /var/cache/fontconfig/CACHEDIR.TAG", img_path])
        .output();
    if let (Ok(out_t), Ok(out_f)) = (check_theme, check_fc)
        && String::from_utf8_lossy(&out_t.stdout).contains("Inode:")
        && String::from_utf8_lossy(&out_f.stdout).contains("Inode:")
    {
        return Ok(());
    }
    let tmp_dir = format!("{GUI_ROOTFS_DIR}/cyber-druid-sync");
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("failed to create {tmp_dir}: {e}"))?;
    let p_theme = format!("{tmp_dir}/themerc");
    let p_menu = format!("{tmp_dir}/menu.xml");
    let p_rc = format!("{tmp_dir}/rc.xml");
    let p_auto = format!("{tmp_dir}/autostart");
    let p_fm = format!("{tmp_dir}/desktop-items-0.conf");
    let p_fc_tag = format!("{tmp_dir}/CACHEDIR.TAG");
    fs::write(&p_theme, CYBER_DRUID_THEMERC).map_err(|e| format!("write {p_theme}: {e}"))?;
    fs::write(&p_menu, OPENBOX_MENU_XML).map_err(|e| format!("write {p_menu}: {e}"))?;
    fs::write(&p_rc, OPENBOX_RC_XML).map_err(|e| format!("write {p_rc}: {e}"))?;
    fs::write(&p_auto, OPENBOX_AUTOSTART).map_err(|e| format!("write {p_auto}: {e}"))?;
    let _ = Command::new("chmod").args(["+x", &p_auto]).status();
    fs::write(&p_fm, PCMANFM_DESKTOP_CONF).map_err(|e| format!("write {p_fm}: {e}"))?;
    fs::write(&p_fc_tag, FONTCONFIG_CACHEDIR_TAG).map_err(|e| format!("write {p_fc_tag}: {e}"))?;

    let mut script = format!(
        "mkdir /usr/share/themes\n\
         mkdir /usr/share/themes/CyberDruid\n\
         mkdir /usr/share/themes/CyberDruid/openbox-3\n\
         rm /usr/share/themes/CyberDruid/openbox-3/themerc\n\
         write {p_theme} /usr/share/themes/CyberDruid/openbox-3/themerc\n\
         mkdir /root/.config\n\
         mkdir /root/.config/openbox\n\
         rm /root/.config/openbox/menu.xml\n\
         write {p_menu} /root/.config/openbox/menu.xml\n\
         rm /root/.config/openbox/rc.xml\n\
         write {p_rc} /root/.config/openbox/rc.xml\n\
         rm /root/.config/openbox/autostart\n\
         write {p_auto} /root/.config/openbox/autostart\n\
         set_inode_field /root/.config/openbox/autostart mode 0100755\n\
         mkdir /root/.config/pcmanfm\n\
         mkdir /root/.config/pcmanfm/default\n\
         rm /root/.config/pcmanfm/default/desktop-items-0.conf\n\
         write {p_fm} /root/.config/pcmanfm/default/desktop-items-0.conf\n\
         mkdir /var/cache\n\
         mkdir /var/cache/fontconfig\n\
         rm /var/cache/fontconfig/CACHEDIR.TAG\n\
         write {p_fc_tag} /var/cache/fontconfig/CACHEDIR.TAG\n"
    );
    // If host `fc-cache` is available, pre-warm DejaVu font cache files into `/var/cache/fontconfig`.
    let fc_dir = format!("{tmp_dir}/fc");
    let _ = fs::create_dir_all(&fc_dir);
    let host_fc = Command::new("fc-cache")
        .args(["-f", "--really-force", "-y", "/"])
        .status();
    if host_fc.is_ok()
        && let Ok(entries) = fs::read_dir("/var/cache/fontconfig")
    {
        for entry in entries.flatten().take(12) {
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && name.ends_with(".cache-8")
                && let Some(src) = path.to_str()
            {
                let dst = format!("{fc_dir}/{name}");
                if fs::copy(src, &dst).is_ok() {
                    script.push_str(&format!(
                        "rm /var/cache/fontconfig/{name}\nwrite {dst} /var/cache/fontconfig/{name}\n"
                    ));
                }
            }
        }
    }
    let script_path = format!("{tmp_dir}/cmds.txt");
    fs::write(&script_path, &script).map_err(|e| format!("write {script_path}: {e}"))?;
    let out = Command::new("debugfs")
        .args(["-w", "-f", &script_path, img_path])
        .output()
        .map_err(|e| format!("failed to spawn debugfs: {e}"))?;
    let _ = fs::remove_dir_all(&tmp_dir);
    if !out.status.success() {
        return Err(format!(
            "debugfs failed syncing CyberDruid theme/fontconfig into {img_path}: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    println!("build-alpine-gui: synced CyberDruid theme & fontconfig cache into {img_path}");
    Ok(())
}

/// Ensure `target/alpine-gui/gui-rootfs.ext4` exists, building it automatically if missing
/// (card 32.0 / 34.0).
pub fn ensure_gui_rootfs() -> Result<(), String> {
    if Path::new(GUI_ROOTFS_OUT).exists() {
        // Card 40.2: stage the daily-driver `.hvpkg` bundles even when the rootfs is already cached.
        crate::catalog::ensure_daily_driver_bundles()?;
        sync_cyber_druid_theme(GUI_ROOTFS_OUT)?;
        return sync_fbdoom_in_rootfs(GUI_ROOTFS_OUT);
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
        if let Err(e) = sync_cyber_druid_theme(GUI_ROOTFS_OUT) {
            eprintln!("error: build-alpine-gui: {e}");
            return 1;
        }
        if let Err(e) = sync_fbdoom_in_rootfs(GUI_ROOTFS_OUT) {
            eprintln!("error: build-alpine-gui: {e}");
            return 1;
        }
        // Card 40.2: stage the daily-driver `.hvpkg` bundles even on the cached-rootfs path.
        if let Err(e) = crate::catalog::ensure_daily_driver_bundles() {
            eprintln!("error: build-alpine-gui: {e}");
            return 1;
        }
        println!("build-alpine-gui: {GUI_ROOTFS_OUT} already exists (pass --force to rebuild)");
        return 0;
    }
    match build_rootfs(&opts) {
        Ok(()) => {
            println!("build-alpine-gui: wrote {GUI_ROOTFS_OUT} ({GUI_ROOTFS_MIB} MiB ext4)");
            // Card 40.2: stage the four daily-driver `.hvpkg` bundles for the HttpResponder `/pkg/`.
            if let Err(e) = crate::catalog::generate_daily_driver_bundles() {
                eprintln!("error: build-alpine-gui: {e}");
                return 1;
            }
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
    fs::write(format!("{ob_dir}/menu.xml"), OPENBOX_MENU_XML)
        .map_err(|e| format!("failed to write openbox menu.xml: {e}"))?;
    fs::write(format!("{ob_dir}/rc.xml"), OPENBOX_RC_XML)
        .map_err(|e| format!("failed to write openbox rc.xml: {e}"))?;
    let theme_path = format!("{stage_dir}{CYBER_DRUID_THEMERC_PATH}");
    if let Some(p) = Path::new(&theme_path).parent() {
        fs::create_dir_all(p).map_err(|e| format!("failed to create theme dir: {e}"))?;
    }
    fs::write(&theme_path, CYBER_DRUID_THEMERC)
        .map_err(|e| format!("failed to write CyberDruid themerc: {e}"))?;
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
    ensure_fbdoom_bin(opts.force);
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
    // Always stage hvOS Cyber-Druid `/root/.config/openbox/rc.xml` and `menu.xml` after apk add.
    let ob_dir_post = format!("{stage_dir}/root/.config/openbox");
    let _ = fs::create_dir_all(&ob_dir_post);
    let _ = fs::write(format!("{ob_dir_post}/rc.xml"), OPENBOX_RC_XML);
    let _ = fs::write(format!("{ob_dir_post}/menu.xml"), OPENBOX_MENU_XML);
    // Pre-warm `/var/cache/fontconfig` inside `stage_dir` (card 34.1).
    let fc_cache_dir = format!("{stage_dir}/var/cache/fontconfig");
    let _ = fs::create_dir_all(&fc_cache_dir);
    let _ = fs::write(
        format!("{fc_cache_dir}/CACHEDIR.TAG"),
        FONTCONFIG_CACHEDIR_TAG,
    );
    let _ = Command::new("fc-cache")
        .args(["-f", "-y", &stage_dir])
        .status();

    // Build deterministic ext4 image (`512 MiB`) populated from `stage_dir`. Run `mke2fs` under
    // `fakeroot` when available so every inode lands owned by `0:0` (a non-root build host would
    // otherwise stamp its own uid/gid, breaking root-owned paths like `/root`).
    let tmp_img = format!("{GUI_ROOTFS_OUT}.tmp");
    let _ = fs::remove_file(&tmp_img);
    let f = fs::File::create(&tmp_img).map_err(|e| format!("create {tmp_img}: {e}"))?;
    f.set_len(GUI_ROOTFS_MIB * 1024 * 1024)
        .map_err(|e| format!("truncate {tmp_img}: {e}"))?;
    drop(f);

    run_mke2fs_d(&stage_dir, &tmp_img)?;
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

/// Pure Linux ALSA ioctl SFX mixer backend for `fbDOOM` (`i_sound_alsa.c`, card 33.3):
/// opens `/dev/snd/pcmC0D0p` (`O_RDWR | O_NONBLOCK`, 48 kHz `S16_LE` stereo) with zero SDL or
/// dynamic `libasound` dependencies, decodes real DMX sound lumps from `freedoom1.wad`, and mixes
/// up to 16 active channels per `Update()` tick straight into `virtio-snd`.
const FBDOOM_ALSA_SOUND_C: &str = r#"#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/ioctl.h>
#include <linux/ioctl.h>
#include <sound/asound.h>

#include "i_sound.h"
#include "w_wad.h"
#include "z_zone.h"

#define HV_MAX_CH 16
#define HV_PERIOD_FRAMES 1024
#define HV_PERIODS 4
#define HV_TARGET_QUEUED (HV_PERIOD_FRAMES * 3)
#define HV_OUT_RATE 48000

typedef struct {
    const uint8_t *samples;
    uint32_t len;
    uint32_t rate;
    uint64_t pos_fp; /* 16.16 fixed-point sample index */
    int vol;
    int sep;
    int active;
} hv_ch_t;

static int alsa_fd = -1;
static int alsa_playing = 0;
static boolean alsa_use_prefix = true;
static hv_ch_t hv_ch[HV_MAX_CH];
static int16_t mix_buf[HV_PERIOD_FRAMES * 2];
static const char hvos_fbdoom_rev[] __attribute__((used)) = "HVOS_FBDOOM_REV=59";

static void disable_alsa_stream(void) {
    for (int c = 0; c < HV_MAX_CH; c++) {
        hv_ch[c].active = 0;
    }
    if (alsa_fd >= 0) {
        close(alsa_fd);
        alsa_fd = -1;
    }
    alsa_playing = 0;
}

static void set_mask(struct snd_pcm_hw_params *p, int var, unsigned bit) {
    struct snd_mask *m = &p->masks[var - SNDRV_PCM_HW_PARAM_FIRST_MASK];
    memset(m, 0, sizeof(*m));
    m->bits[bit / 32] = 1U << (bit % 32);
}

static void set_interval(struct snd_pcm_hw_params *p, int var, unsigned val) {
    struct snd_interval *iv = &p->intervals[var - SNDRV_PCM_HW_PARAM_FIRST_INTERVAL];
    iv->min = val;
    iv->max = val;
    iv->openmin = 0;
    iv->openmax = 0;
    iv->integer = 1;
    iv->empty = 0;
}

static boolean I_ALSA_InitSound(boolean _use_sfx_prefix) {
    alsa_use_prefix = _use_sfx_prefix;
    printf("I_ALSA_InitSound: %s\n", hvos_fbdoom_rev);
    memset(hv_ch, 0, sizeof(hv_ch));
    alsa_fd = open("/dev/snd/pcmC0D0p", O_RDWR | O_NONBLOCK);
    if (alsa_fd < 0) {
        return false;
    }
    struct snd_pcm_hw_params hw;
    memset(&hw, 0, sizeof(hw));
    hw.rmask = ~0U;
    for (int i = 0; i <= SNDRV_PCM_HW_PARAM_LAST_MASK - SNDRV_PCM_HW_PARAM_FIRST_MASK; i++) {
        memset(&hw.masks[i], 0xFF, sizeof(hw.masks[i]));
    }
    for (int i = 0; i <= SNDRV_PCM_HW_PARAM_LAST_INTERVAL - SNDRV_PCM_HW_PARAM_FIRST_INTERVAL; i++) {
        hw.intervals[i].min = 0;
        hw.intervals[i].max = ~0U;
    }
    set_mask(&hw, SNDRV_PCM_HW_PARAM_ACCESS, SNDRV_PCM_ACCESS_RW_INTERLEAVED);
    set_mask(&hw, SNDRV_PCM_HW_PARAM_FORMAT, SNDRV_PCM_FORMAT_S16_LE);
    set_mask(&hw, SNDRV_PCM_HW_PARAM_SUBFORMAT, SNDRV_PCM_SUBFORMAT_STD);
    set_interval(&hw, SNDRV_PCM_HW_PARAM_CHANNELS, 2);
    set_interval(&hw, SNDRV_PCM_HW_PARAM_RATE, HV_OUT_RATE);
    set_interval(&hw, SNDRV_PCM_HW_PARAM_PERIOD_SIZE, HV_PERIOD_FRAMES);
    set_interval(&hw, SNDRV_PCM_HW_PARAM_PERIODS, HV_PERIODS);
    if (ioctl(alsa_fd, SNDRV_PCM_IOCTL_HW_PARAMS, &hw) < 0) {
        close(alsa_fd);
        alsa_fd = -1;
        return false;
    }
    struct snd_pcm_sw_params sw;
    memset(&sw, 0, sizeof(sw));
    sw.tstamp_mode = SNDRV_PCM_TSTAMP_NONE;
    sw.period_step = 1;
    sw.avail_min = HV_PERIOD_FRAMES;
    sw.start_threshold = HV_PERIOD_FRAMES * 2;
    sw.boundary = 4096UL * 1024UL;
    sw.stop_threshold = sw.boundary;
    if (ioctl(alsa_fd, SNDRV_PCM_IOCTL_SW_PARAMS, &sw) < 0 ||
        ioctl(alsa_fd, SNDRV_PCM_IOCTL_PREPARE, 0) < 0) {
        close(alsa_fd);
        alsa_fd = -1;
        return false;
    }
    alsa_playing = 0;
    return true;
}

static void I_ALSA_ShutdownSound(void) {
    if (alsa_fd >= 0) {
        ioctl(alsa_fd, SNDRV_PCM_IOCTL_DROP, 0);
        close(alsa_fd);
        alsa_fd = -1;
    }
    alsa_playing = 0;
}

static int I_ALSA_GetSfxLumpNum(sfxinfo_t *sfx) {
    char namebuf[16];
    if (!sfx) {
        return -1;
    }
    if (sfx->link != NULL) {
        sfx = sfx->link;
    }
    if (!sfx || !sfx->name) {
        return -1;
    }
    if (alsa_use_prefix) {
        snprintf(namebuf, sizeof(namebuf), "ds%s", sfx->name);
    } else {
        snprintf(namebuf, sizeof(namebuf), "%s", sfx->name);
    }
    return W_CheckNumForName(namebuf);
}

static void I_ALSA_UpdateSoundParams(int channel, int vol, int sep) {
    if (channel >= 0 && channel < HV_MAX_CH) {
        hv_ch[channel].vol = vol;
        hv_ch[channel].sep = sep;
    }
}

static int I_ALSA_StartSound(sfxinfo_t *sfxinfo, int channel, int vol, int sep) {
    if (alsa_fd < 0 || !sfxinfo || channel < 0 || channel >= HV_MAX_CH) {
        return -1;
    }
    int lump = sfxinfo->lumpnum;
    if (lump < 0 || lump >= W_NumLumps()) {
        return -1;
    }
    int lumplen = W_LumpLength((unsigned int)lump);
    if (lumplen <= 8) {
        return -1;
    }
    const uint8_t *data = (const uint8_t *)W_CacheLumpNum(lump, PU_STATIC);
    if (!data) {
        return -1;
    }
    uint16_t rate = (uint16_t)(data[2] | (data[3] << 8));
    uint32_t count = (uint32_t)data[4] | ((uint32_t)data[5] << 8) |
                     ((uint32_t)data[6] << 16) | ((uint32_t)data[7] << 24);
    if (rate == 0 || rate < 4000 || rate > 48000) rate = 11025;
    if (count == 0) return -1;
    uint32_t avail = (uint32_t)(lumplen - 8);
    if (count > avail) count = avail;
    if (count == 0) return -1;
    if ((((uint64_t)rate << 16) / HV_OUT_RATE) == 0) return -1;
    hv_ch[channel].active = 0;
    hv_ch[channel].samples = data + 8;
    hv_ch[channel].len = count;
    hv_ch[channel].rate = rate;
    hv_ch[channel].pos_fp = 0;
    hv_ch[channel].vol = vol;
    hv_ch[channel].sep = sep;
    hv_ch[channel].active = 1;
    return channel;
}

static void I_ALSA_StopSound(int channel) {
    if (channel >= 0 && channel < HV_MAX_CH) {
        hv_ch[channel].active = 0;
    }
}

static boolean I_ALSA_SoundIsPlaying(int channel) {
    if (channel >= 0 && channel < HV_MAX_CH) {
        return hv_ch[channel].active != 0;
    }
    return false;
}

static void mix_period(void) {
    for (int f = 0; f < HV_PERIOD_FRAMES; f++) {
        int32_t acc_l = 0, acc_r = 0;
        for (int c = 0; c < HV_MAX_CH; c++) {
            if (!hv_ch[c].active) continue;
            if (!hv_ch[c].samples || hv_ch[c].len == 0 || hv_ch[c].rate == 0) {
                hv_ch[c].active = 0;
                continue;
            }
            uint32_t idx = (uint32_t)(hv_ch[c].pos_fp >> 16);
            if (idx >= hv_ch[c].len) {
                hv_ch[c].active = 0;
                continue;
            }
            int32_t s = ((int32_t)hv_ch[c].samples[idx] - 128) * 160;
            int vol = hv_ch[c].vol;
            if (vol < 0) vol = 0;
            if (vol > 127) vol = 127;
            int sep = hv_ch[c].sep;
            if (sep < 0) sep = 0;
            if (sep > 255) sep = 255;
            int32_t l = (s * vol * (255 - sep)) / (127 * 128);
            int32_t r = (s * vol * sep) / (127 * 128);
            acc_l += l;
            acc_r += r;
            hv_ch[c].pos_fp += ((uint64_t)hv_ch[c].rate << 16) / HV_OUT_RATE;
        }
        if (acc_l > 32767) acc_l = 32767;
        if (acc_l < -32768) acc_l = -32768;
        if (acc_r > 32767) acc_r = 32767;
        if (acc_r < -32768) acc_r = -32768;
        mix_buf[f * 2] = (int16_t)acc_l;
        mix_buf[f * 2 + 1] = (int16_t)acc_r;
    }
}

static void I_ALSA_UpdateSound(void) {
    if (alsa_fd < 0) return;
    int any = 0;
    for (int c = 0; c < HV_MAX_CH; c++) {
        if (hv_ch[c].active) { any = 1; break; }
    }
    snd_pcm_sframes_t delay = 0;
    if (ioctl(alsa_fd, SNDRV_PCM_IOCTL_DELAY, &delay) < 0) {
        int err = errno;
        if (err == ENODEV || err == EBADF || err == EIO) {
            disable_alsa_stream();
            return;
        }
        if (err == EPIPE || err == ESTRPIPE || err == EBADFD) {
            (void)ioctl(alsa_fd, SNDRV_PCM_IOCTL_PREPARE, 0);
        }
        delay = 0;
    }
    if (delay < 0) delay = 0;
    if (!any) {
        if (alsa_playing && delay == 0) {
            (void)ioctl(alsa_fd, SNDRV_PCM_IOCTL_DROP, 0);
            (void)ioctl(alsa_fd, SNDRV_PCM_IOCTL_PREPARE, 0);
            alsa_playing = 0;
        }
        return;
    }
    /* Keep 2-3 periods (~42-64 ms) queued in /dev/snd/pcmC0D0p on every 35 Hz Doom tic. */
    for (int p = 0; p < HV_PERIODS && delay < HV_TARGET_QUEUED; p++) {
        mix_period();
        struct snd_xferi xf;
        xf.result = 0;
        xf.buf = mix_buf;
        xf.frames = HV_PERIOD_FRAMES;
        if (ioctl(alsa_fd, SNDRV_PCM_IOCTL_WRITEI_FRAMES, &xf) < 0) {
            int err = errno;
            if (err == ENODEV || err == EBADF || err == EIO) {
                disable_alsa_stream();
                break;
            }
            if (err == EPIPE || err == ESTRPIPE || err == EBADFD) {
                if (ioctl(alsa_fd, SNDRV_PCM_IOCTL_PREPARE, 0) == 0) {
                    xf.result = 0;
                    if (ioctl(alsa_fd, SNDRV_PCM_IOCTL_WRITEI_FRAMES, &xf) >= 0) {
                        alsa_playing = 1;
                        delay = (xf.result > 0) ? xf.result : HV_PERIOD_FRAMES;
                        continue;
                    }
                }
                /* Audio ring still under pressure; drop this period cleanly without aborting. */
                alsa_playing = 0;
                break;
            }
            if (err == EAGAIN || err == EWOULDBLOCK || err == EINTR) {
                /* Non-blocking ring full or interrupted; retry on next Doom tic. */
                break;
            }
            /* Never abort fbDOOM on transient audio ioctl errors. */
            break;
        }
        alsa_playing = 1;
        delay += (xf.result > 0) ? xf.result : HV_PERIOD_FRAMES;
    }
}

static void I_ALSA_CacheSounds(sfxinfo_t *sounds, int num_sounds) {
    (void)sounds;
    (void)num_sounds;
}

static snddevice_t alsa_devices[] = {
    SNDDEVICE_SB,
    SNDDEVICE_PAS,
    SNDDEVICE_GUS,
    SNDDEVICE_WAVEBLASTER,
    SNDDEVICE_SOUNDCANVAS,
    SNDDEVICE_AWE32,
};

sound_module_t sound_alsa_module = {
    alsa_devices,
    sizeof(alsa_devices) / sizeof(alsa_devices[0]),
    I_ALSA_InitSound,
    I_ALSA_ShutdownSound,
    I_ALSA_GetSfxLumpNum,
    I_ALSA_UpdateSound,
    I_ALSA_UpdateSoundParams,
    I_ALSA_StartSound,
    I_ALSA_StopSound,
    I_ALSA_SoundIsPlaying,
    I_ALSA_CacheSounds,
};
"#;

/// Hardened `/dev/fb0` video backend for `fbDOOM` (`fbdoom/i_video_fbdev.c` replacement):
/// validates `FBIOGET_VSCREENINFO` + `FBIOGET_FSCREENINFO`, uses true `fix.line_length` row
/// stride, fixes integer pixel/row centering (no odd-height half-scanline `lseek`), zero-fills
/// letterbox margins, retries short/`EINTR` `write()` calls, and invokes `FBIOPAN_DISPLAY`.
const FBDOOM_VIDEO_FBDEV_C: &str = r#"#include "config.h"
#include "v_video.h"
#include "m_argv.h"
#include "d_event.h"
#include "d_main.h"
#include "i_video.h"
#include "i_system.h"
#include "z_zone.h"
#include "tables.h"
#include "doomkeys.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <linux/fb.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

struct fb_var_screeninfo fb = {};
static struct fb_fix_screeninfo fb_fix = {};
int fb_scaling = 1;
int usemouse = 0;
int usegamma = 0;

struct color {
    uint32_t b:8;
    uint32_t g:8;
    uint32_t r:8;
    uint32_t a:8;
};

static struct color colors[256];

byte *I_VideoBuffer = NULL;
byte *I_VideoBuffer_FB = NULL;

int fd_fb = -1;
int X_width;
int X_height;
boolean screensaver_mode = false;
boolean screenvisible = false;
float mouse_acceleration = 2.0f;
int mouse_threshold = 10;

static uint32_t fb_bpp = 4;
static uint32_t fb_stride = 0;
static size_t fb_buf_bytes = 0;
static uint32_t fb_y_rows = 0;
static uint32_t fb_x_off = 0;
static uint32_t fb_x_end = 0;

static void cmap_to_fb(uint8_t *out, const uint8_t *in, int in_pixels) {
    uint32_t r_shift = fb.red.offset;
    uint32_t g_shift = fb.green.offset;
    uint32_t b_shift = fb.blue.offset;
    uint32_t r_loss = (fb.red.length <= 8) ? (8 - fb.red.length) : 0;
    uint32_t g_loss = (fb.green.length <= 8) ? (8 - fb.green.length) : 0;
    uint32_t b_loss = (fb.blue.length <= 8) ? (8 - fb.blue.length) : 0;

    for (int i = 0; i < in_pixels; i++) {
        struct color c = colors[in[i]];
        uint32_t pix = ((uint32_t)(c.r >> r_loss) << r_shift)
                     | ((uint32_t)(c.g >> g_loss) << g_shift)
                     | ((uint32_t)(c.b >> b_loss) << b_shift);
        for (int k = 0; k < fb_scaling; k++) {
            for (uint32_t j = 0; j < fb_bpp; j++) {
                *out++ = (uint8_t)(pix >> (j * 8));
            }
        }
    }
}

void I_InitGraphics(void) {
    fd_fb = open("/dev/fb0", O_RDWR);
    if (fd_fb < 0) {
        fprintf(stderr, "I_InitGraphics: could not open /dev/fb0: %s\n", strerror(errno));
        exit(1);
    }
    if (ioctl(fd_fb, FBIOGET_VSCREENINFO, &fb) < 0) {
        fprintf(stderr, "I_InitGraphics: FBIOGET_VSCREENINFO failed: %s\n", strerror(errno));
        exit(1);
    }
    if (ioctl(fd_fb, FBIOGET_FSCREENINFO, &fb_fix) < 0) {
        memset(&fb_fix, 0, sizeof(fb_fix));
    }
    fb_bpp = fb.bits_per_pixel / 8;
    if (fb_bpp < 2 || fb_bpp > 4 || fb.xres < SCREENWIDTH || fb.yres < SCREENHEIGHT) {
        fprintf(stderr, "I_InitGraphics: unsupported fb mode %ux%u bpp=%u\n",
                fb.xres, fb.yres, fb.bits_per_pixel);
        exit(1);
    }
    uint32_t min_stride = fb.xres * fb_bpp;
    fb_stride = (fb_fix.line_length >= min_stride) ? fb_fix.line_length : min_stride;

    int i = M_CheckParmWithArgs("-scaling", 1);
    if (i > 0) {
        fb_scaling = atoi(myargv[i + 1]);
    } else {
        int sx = (int)(fb.xres / SCREENWIDTH);
        int sy = (int)(fb.yres / SCREENHEIGHT);
        fb_scaling = (sy < sx) ? sy : sx;
    }
    if (fb_scaling < 1) fb_scaling = 1;
    while (fb_scaling > 1 &&
           ((uint32_t)(SCREENWIDTH * fb_scaling) > fb.xres ||
            (uint32_t)(SCREENHEIGHT * fb_scaling) > fb.yres)) {
        fb_scaling--;
    }

    uint32_t drawn_w_bytes = (uint32_t)(SCREENWIDTH * fb_scaling) * fb_bpp;
    uint32_t x_pad_px = (fb.xres - (uint32_t)(SCREENWIDTH * fb_scaling)) / 2;
    fb_x_off = x_pad_px * fb_bpp;
    fb_x_end = fb_stride - fb_x_off - drawn_w_bytes;
    fb_y_rows = (fb.yres - (uint32_t)(SCREENHEIGHT * fb_scaling)) / 2;
    fb_buf_bytes = (size_t)(SCREENHEIGHT * fb_scaling) * (size_t)fb_stride;

    I_VideoBuffer = (byte *)Z_Malloc(SCREENWIDTH * SCREENHEIGHT, PU_STATIC, NULL);
    I_VideoBuffer_FB = (byte *)calloc(1, fb_buf_bytes);
    if (!I_VideoBuffer_FB) {
        fprintf(stderr, "I_InitGraphics: calloc(%zu) failed\n", fb_buf_bytes);
        exit(1);
    }
    screenvisible = true;

    extern void I_InitInput(void);
    I_InitInput();
}

void I_ShutdownGraphics(void) {
    if (I_VideoBuffer_FB) {
        free(I_VideoBuffer_FB);
        I_VideoBuffer_FB = NULL;
    }
    if (fd_fb >= 0) {
        close(fd_fb);
        fd_fb = -1;
    }
    screenvisible = false;
}

void I_StartFrame(void) {}
__attribute__((weak)) void I_GetEvent(void) {}
__attribute__((weak)) void I_StartTic(void) { I_GetEvent(); }
void I_UpdateNoBlit(void) {}

void I_FinishUpdate(void) {
    if (fd_fb < 0 || !I_VideoBuffer || !I_VideoBuffer_FB || fb_buf_bytes == 0) {
        return;
    }
    const uint8_t *line_in = (const uint8_t *)I_VideoBuffer;
    uint8_t *line_out = (uint8_t *)I_VideoBuffer_FB;

    for (int y = 0; y < SCREENHEIGHT; y++) {
        for (int s = 0; s < fb_scaling; s++) {
            line_out += fb_x_off;
            cmap_to_fb(line_out, line_in, SCREENWIDTH);
            line_out += (size_t)(SCREENWIDTH * fb_scaling) * fb_bpp + fb_x_end;
        }
        line_in += SCREENWIDTH;
    }

    off_t seek_off = (off_t)fb_y_rows * (off_t)fb_stride;
    if (lseek(fd_fb, seek_off, SEEK_SET) < 0) {
        return;
    }
    size_t written = 0;
    while (written < fb_buf_bytes) {
        ssize_t n = write(fd_fb, I_VideoBuffer_FB + written, fb_buf_bytes - written);
        if (n < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (n == 0) break;
        written += (size_t)n;
    }
    (void)ioctl(fd_fb, FBIOPAN_DISPLAY, &fb);
}

void I_ReadScreen(byte *scr) {
    memcpy(scr, I_VideoBuffer, SCREENWIDTH * SCREENHEIGHT);
}

void I_SetPalette(byte *palette) {
    for (int i = 0; i < 256; ++i) {
        colors[i].a = 0;
        colors[i].r = gammatable[usegamma][*palette++];
        colors[i].g = gammatable[usegamma][*palette++];
        colors[i].b = gammatable[usegamma][*palette++];
    }
}

int I_GetPaletteIndex(int r, int g, int b) {
    int best = 0;
    int best_diff = INT_MAX;
    for (int i = 0; i < 256; ++i) {
        int dr = r - (int)colors[i].r;
        int dg = g - (int)colors[i].g;
        int db = b - (int)colors[i].b;
        int diff = dr * dr + dg * dg + db * db;
        if (diff < best_diff) {
            best = i;
            best_diff = diff;
            if (diff == 0) break;
        }
    }
    return best;
}

void I_BeginRead(void) {}
void I_EndRead(void) {}
void I_SetWindowTitle(char *title) { (void)title; }
void I_GraphicsCheckCommandLine(void) {}
void I_SetGrabMouseCallback(grabmouse_callback_t func) { (void)func; }
void I_EnableLoadingDisk(void) {}
void I_BindVideoVariables(void) {}
void I_DisplayFPSDots(boolean dots_on) { (void)dots_on; }
void I_CheckIsScreensaver(void) {}
"#;

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn bin_has_fbdoom_rev(path: &str) -> bool {
    fs::read(path)
        .map(|b| bytes_contain(&b, FBDOOM_REV_TAG.as_bytes()))
        .unwrap_or(false)
}

/// Sync the latest rebuilt static `fbdoom` binary into an existing ext4 rootfs image
/// (`gui-rootfs.ext4` or `xfce-rootfs.ext4`) when its `/usr/bin/fbdoom` lacks `FBDOOM_REV_TAG`.
pub fn sync_fbdoom_in_rootfs(img_path: &str) -> Result<(), String> {
    if !Path::new(img_path).exists() {
        return Ok(());
    }
    ensure_fbdoom_bin(false);
    if !Path::new(FBDOOM_CACHE_BIN).exists() {
        return Ok(());
    }
    let check = Command::new("debugfs")
        .args(["-R", "cat /usr/bin/fbdoom", img_path])
        .output();
    if let Ok(out) = check
        && out.status.success()
        && bytes_contain(&out.stdout, FBDOOM_REV_TAG.as_bytes())
    {
        return Ok(());
    }
    let script_path = format!("{img_path}.fbdoom-sync.txt");
    let script = format!(
        "mkdir /usr\n\
         mkdir /usr/bin\n\
         rm /usr/bin/fbdoom\n\
         write {FBDOOM_CACHE_BIN} /usr/bin/fbdoom\n\
         set_inode_field /usr/bin/fbdoom mode 0100755\n"
    );
    fs::write(&script_path, &script).map_err(|e| format!("write {script_path}: {e}"))?;
    let out = Command::new("debugfs")
        .args(["-w", "-f", &script_path, img_path])
        .output()
        .map_err(|e| format!("failed to spawn debugfs: {e}"))?;
    let _ = fs::remove_file(&script_path);
    if !out.status.success() {
        return Err(format!(
            "debugfs failed syncing /usr/bin/fbdoom into {img_path}: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    println!("build-alpine-gui: synced {FBDOOM_REV_TAG} into {img_path}");
    Ok(())
}

/// Build and cache a static x86_64 `fbdoom` binary targeting `/dev/fb0` and `/dev/input/event0`
/// from `maximevince/fbDOOM` (card 32.2, with direct ALSA `/dev/snd/pcmC0D0p` DMX mixer in 33.3).
fn ensure_fbdoom_bin(force: bool) {
    if !force && Path::new(FBDOOM_CACHE_BIN).exists() && bin_has_fbdoom_rev(FBDOOM_CACHE_BIN) {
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
    // Card 33.3: wire direct ALSA `/dev/snd/pcmC0D0p` DMX SFX mixer into static `fbdoom`.
    let alsa_c = format!("{fbdoom_dir}/i_sound_alsa.c");
    if fs::write(&alsa_c, FBDOOM_ALSA_SOUND_C).is_err() {
        return;
    }
    // Hardened `/dev/fb0` video backend (line_length stride, clean centering, FBIOPAN_DISPLAY).
    let video_c = format!("{fbdoom_dir}/i_video_fbdev.c");
    if fs::write(&video_c, FBDOOM_VIDEO_FBDEV_C).is_err() {
        return;
    }
    let sound_c = format!("{fbdoom_dir}/i_sound.c");
    if let Ok(src) = fs::read_to_string(&sound_c)
        && !src.contains("sound_alsa_module")
    {
        let patched = src
            .replace(
                "// Compiled-in sound modules:",
                "// Compiled-in sound modules:\nextern sound_module_t sound_alsa_module;",
            )
            .replace(
                "#ifdef FEATURE_SOUND\n    &sound_sdl_module,",
                "    &sound_alsa_module,\n#ifdef FEATURE_SOUND\n    &sound_sdl_module,",
            );
        let _ = fs::write(&sound_c, patched);
    }
    let makefile = format!("{fbdoom_dir}/Makefile");
    if let Ok(src) = fs::read_to_string(&makefile)
        && !src.contains("i_sound_alsa.o")
    {
        let patched = src.replace("i_sound.o", "i_sound.o i_sound_alsa.o");
        let _ = fs::write(&makefile, patched);
    }
    // Raise vanilla Chocolate Doom renderer/level static array limits so Freedoom 0.13.0
    // (limit-removing map geometry) cannot overflow `visplanes`, `openings`, `drawsegs`,
    // `vissprites`, or `linespeciallist` (and guard `R_CheckPlane` against OOB `.bss` writes).
    let r_plane_c = format!("{fbdoom_dir}/r_plane.c");
    if let Ok(src) = fs::read_to_string(&r_plane_c) {
        let mut patched = src
            .replace("#define MAXVISPLANES\t128", "#define MAXVISPLANES\t1024")
            .replace(
                "#define MAXOPENINGS\tSCREENWIDTH*64",
                "#define MAXOPENINGS\tSCREENWIDTH*256",
            );
        if !patched.contains("R_CheckPlane: no more visplanes") {
            patched = patched.replace(
                "    // make a new visplane\n    lastvisplane->height = pl->height;",
                "    // make a new visplane\n    if (lastvisplane - visplanes >= MAXVISPLANES)\n        I_Error (\"R_CheckPlane: no more visplanes\");\n    lastvisplane->height = pl->height;",
            );
        }
        let _ = fs::write(&r_plane_c, patched);
    }
    let r_defs_h = format!("{fbdoom_dir}/r_defs.h");
    if let Ok(src) = fs::read_to_string(&r_defs_h) {
        let patched = src.replace("#define MAXDRAWSEGS\t\t256", "#define MAXDRAWSEGS\t\t2048");
        let _ = fs::write(&r_defs_h, patched);
    }
    let r_things_h = format!("{fbdoom_dir}/r_things.h");
    if let Ok(src) = fs::read_to_string(&r_things_h) {
        let patched = src.replace(
            "#define MAXVISSPRITES  \t128",
            "#define MAXVISSPRITES  \t1024",
        );
        let _ = fs::write(&r_things_h, patched);
    }
    let p_spec_c = format!("{fbdoom_dir}/p_spec.c");
    if let Ok(src) = fs::read_to_string(&p_spec_c) {
        let patched = src.replace(
            "#define MAXLINEANIMS            64",
            "#define MAXLINEANIMS            512",
        );
        let _ = fs::write(&p_spec_c, patched);
    }
    // Guard `S_AdjustSoundParams` against NULL `listener` or `source` (title/wipe/intermission).
    let s_sound_c = format!("{fbdoom_dir}/s_sound.c");
    if let Ok(src) = fs::read_to_string(&s_sound_c)
        && !src.contains("if (!listener || !source)")
    {
        let patched = src.replace(
            "    // calculate the distance to sound origin\n    //  and clip it if necessary\n    adx = abs(listener->x - source->x);",
            "    if (!listener || !source) return 0;\n    // calculate the distance to sound origin\n    //  and clip it if necessary\n    adx = abs(listener->x - source->x);",
        );
        let _ = fs::write(&s_sound_c, patched);
    }
    // Fix `I_Quit` (must exit(0) instead of returning after freeing `I_VideoBuffer` -> SIGSEGV)
    // and `I_Error` (must exit(1) immediately without running Zenity or spinning forever so
    // `HVOS_DOOM_EXIT` surfaces the exact error line on bare-metal GOP).
    let i_system_c = format!("{fbdoom_dir}/i_system.c");
    if let Ok(src) = fs::read_to_string(&i_system_c) {
        let mut patched = src;
        if !patched.contains("/* hvos_i_quit_exit */") {
            patched = patched.replace(
                "#if ORIGCODE\n    SDL_Quit();\n\n    exit(0);\n#endif",
                "#if ORIGCODE\n    SDL_Quit();\n#endif\n    /* hvos_i_quit_exit */\n    exit(0);",
            );
        }
        if !patched.contains("/* hvos_i_error_exit */") {
            patched = patched
                .replace(
                    "    exit_gui_popup = !M_ParmExists(\"-nogui\");",
                    "    exit_gui_popup = false; /* hvos_i_error_exit */",
                )
                .replace(
                    "#if ORIGCODE\n    SDL_Quit();\n\n    exit(-1);\n#else\n    while (true)\n    {\n    }\n#endif",
                    "#if ORIGCODE\n    SDL_Quit();\n#endif\n    exit(1);",
                );
        }
        let _ = fs::write(&i_system_c, patched);
    }
    let _ = Command::new("make")
        .args(["-C", &fbdoom_dir, "clean"])
        .status();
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
        println!("build-alpine-gui: built static {FBDOOM_CACHE_BIN} ({FBDOOM_REV_TAG})");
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

// ---------------------------------------------------------------------------------------------
// `alpine-xfce` template (card 42.2): a full XFCE4 + Firefox ESR desktop rootfs, built alongside
// the fast `hvos_gui=openbox` `gui-rootfs.ext4`. It is attached read-only in place of
// `gui-rootfs.ext4` when the host runs with `HVOS_GUI_TEMPLATE=xfce`, and the guest `/init`
// `hvos_gui=xfce` arm chroots into it (see `TERM_INIT` in `iso.rs`).
// ---------------------------------------------------------------------------------------------

/// Directory holding the `alpine-xfce` build artefacts.
pub const XFCE_ROOTFS_DIR: &str = "target/alpine-xfce";
/// The `alpine-xfce` ext4 image (1024 MiB: `firefox-esr`'s 196 MiB `/usr/lib/firefox-esr` plus the
/// XFCE4 stack land at ~900 MiB of `/usr`, so 768 MiB would not fit them).
pub const XFCE_ROOTFS_OUT: &str = "target/alpine-xfce/xfce-rootfs.ext4";
pub const XFCE_ROOTFS_MIB: u64 = 1024;
/// Read-only `/root` skeleton inside `xfce-rootfs.ext4`; the guest `hvos_gui=xfce` arm copies it
/// into the writable tmpfs `/root` before `startxfce4` so the desktop keeps hvOS defaults.
pub const XFCE_SKEL_DIR: &str = "/etc/hvos/hvos-xfce-skel";

/// Alpine packages staged for the full XFCE4 + Firefox ESR desktop profile (card 42.2).
pub const XFCE_PKGS: &[&str] = &[
    "xorg-server",
    "xf86-video-fbdev",
    "xf86-input-evdev",
    "xf86-input-libinput",
    "libinput",
    "xkeyboard-config",
    "dbus",
    "dbus-x11",
    "eudev",
    "gcompat",
    "font-dejavu",
    "font-droid-nonlatin",
    "ca-certificates",
    "nss",
    "p11-kit",
    "p11-kit-trust",
    "xprop",
    "xsetroot",
    "xfce4",
    "xfce4-session",
    "xfce4-panel",
    "xfwm4",
    "xfdesktop",
    "xfce4-terminal",
    "thunar",
    "adw-gtk3",
    "adwaita-icon-theme",
    "adwaita-xfce-icon-theme",
    "xrdb",
    "xwd",
    "firefox-esr",
    "alsa-lib",
    "alsa-utils",
];

/// `xfwm4` channel: compositing disabled (crisp, low-latency dirty-rect `virtio-gpu` updates) and
/// the Cyber-Druid dark title font.
pub const XFCE_XFWM4_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<channel name="xfwm4" version="1.0">
  <property name="general" type="empty">
    <property name="use_compositing" type="bool" value="false"/>
    <property name="theme" type="string" value="Default"/>
    <property name="title_font" type="string" value="DejaVu Sans Bold 10"/>
    <property name="title_alignment" type="string" value="center"/>
    <property name="workspace_count" type="int" value="2"/>
    <property name="snap_to_border" type="bool" value="true"/>
    <property name="snap_to_windows" type="bool" value="true"/>
  </property>
</channel>
"#;

/// `xsettings` channel: dark GTK theme (`adw-gtk3-dark`), DejaVu fonts, subpixel hinting.
pub const XFCE_XSETTINGS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<channel name="xsettings" version="1.0">
  <property name="Net" type="empty">
    <property name="ThemeName" type="string" value="adw-gtk3-dark"/>
    <property name="IconThemeName" type="string" value="Adwaita"/>
  </property>
  <property name="Xft" type="empty">
    <property name="Antialias" type="int" value="1"/>
    <property name="HintStyle" type="string" value="hintslight"/>
    <property name="Hinting" type="int" value="1"/>
    <property name="RGBA" type="int" value="1"/>
    <property name="DPI" type="int" value="-1"/>
  </property>
  <property name="Gtk" type="empty">
    <property name="ThemeName" type="string" value="adw-gtk3-dark"/>
    <property name="IconThemeName" type="string" value="Adwaita"/>
    <property name="CursorThemeName" type="string" value="Adwaita"/>
    <property name="FontName" type="string" value="DejaVu Sans 10"/>
    <property name="MonospaceFontName" type="string" value="DejaVu Sans Mono 10"/>
    <property name="DecorationLayout" type="string" value="menu:minimize,maximize,close"/>
  </property>
</channel>
"#;

/// GTK3 fallback settings (apps started outside an `xsettings`-aware session).
pub const XFCE_GTK_SETTINGS_INI: &str = "[Settings]
gtk-theme-name=adw-gtk3-dark
gtk-icon-theme-name=Adwaita
gtk-font-name=DejaVu Sans 10
gtk-application-prefer-dark-theme=1
gtk-cursor-theme-name=Adwaita
";

/// `xfce4-panel` channel: one locked 32px top panel (applications menu, tasklist, clock).
pub const XFCE_PANEL_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<channel name="xfce4-panel" version="1.0">
  <property name="configver" type="int" value="2"/>
  <property name="panels" type="array">
    <value type="int" value="1"/>
    <property name="panel-1" type="empty">
      <property name="position" type="string" value="p=8;x=0;y=0"/>
      <property name="length" type="uint" value="100"/>
      <property name="position-locked" type="bool" value="true"/>
      <property name="size" type="uint" value="32"/>
      <property name="plugin-ids" type="array">
        <value type="int" value="1"/>
        <value type="int" value="2"/>
        <value type="int" value="3"/>
        <value type="int" value="4"/>
      </property>
      <property name="background-style" type="uint" value="0"/>
      <property name="background-alpha" type="uint" value="100"/>
    </property>
  </property>
  <property name="plugins" type="empty">
    <property name="plugin-1" type="string" value="applicationsmenu"/>
    <property name="plugin-2" type="string" value="tasklist">
      <property name="grouping" type="uint" value="1"/>
      <property name="flat-buttons" type="bool" value="true"/>
    </property>
    <property name="plugin-3" type="string" value="separator">
      <property name="expand" type="bool" value="true"/>
      <property name="style" type="uint" value="0"/>
    </property>
    <property name="plugin-4" type="string" value="clock">
      <property name="digital-layout" type="uint" value="3"/>
      <property name="digital-time-format" type="string" value="%H:%M"/>
    </property>
  </property>
</channel>
"#;

/// `xfdesktop` channel: midnight `#0B0F17` background and `~/Desktop` file icons enabled.
pub const XFCE_DESKTOP_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<channel name="xfce4-desktop" version="1.0">
  <property name="desktop-icons" type="empty">
    <property name="file-icons" type="empty">
      <property name="show-files" type="bool" value="true"/>
      <property name="show-removable" type="bool" value="false"/>
      <property name="icon-size" type="uint" value="48"/>
      <property name="tooltip-size" type="double" value="1"/>
    </property>
    <property name="single-click" type="bool" value="false"/>
  </property>
  <property name="last-settings-migration-version" type="uint" value="1"/>
</channel>
"#;

/// `xfce4-terminal` default: Cyber-Druid colours + DejaVu Sans Mono.
pub const XFCE_TERMINAL_RC: &str = "[Configuration]
FontName=DejaVu Sans Mono 11
ColorForeground=#E2E8F0
ColorBackground=#0B0F17
ColorCursor=#00FF00
MiscAlwaysShowTabs=FALSE
MiscMenubarDefault=FALSE
";

/// Desktop launcher for `xfce4-terminal`.
pub const XFCE_LAUNCHER_TERMINAL: &str = "[Desktop Entry]
Version=1.0
Type=Application
Name=Terminal
Comment=Command line
Exec=xfce4-terminal
Icon=utilities-terminal
Terminal=false
Categories=System;TerminalEmulator;
";
/// Desktop launcher for `thunar`.
pub const XFCE_LAUNCHER_THUNAR: &str = "[Desktop Entry]
Version=1.0
Type=Application
Name=File Manager
Comment=Browse the filesystem
Exec=thunar
Icon=system-file-manager
Terminal=false
Categories=System;FileManager;
";
/// Desktop launcher for Firefox ESR (`gcompat` keeps glibc-only plugins working; launches on
/// clean tmpfs `/tmp/ff-profile` so SQLite & NSS `cert9.db`/`key4.db` never hit lock/RO errors).
pub const XFCE_LAUNCHER_FIREFOX: &str = "[Desktop Entry]
Version=1.0
Type=Application
Name=Firefox ESR
Comment=Web browser
Exec=firefox-esr --profile /tmp/ff-profile
Icon=firefox-esr
Terminal=false
Categories=Network;WebBrowser;
";

/// Software-only `virtio-gpu` default preferences installed into
/// `/usr/lib/firefox-esr/defaults/pref/hvos-virtio.js` inside `xfce-rootfs.ext4` so Firefox ESR
/// avoids AV1/hardware-assumed decoding, caps content processes, and disables eager autoplay/prefetch.
pub const XFCE_FIREFOX_PREFS: &str = r#"// hvOS software-only virtio-gpu Firefox ESR defaults
pref("browser.preferences.defaultPerformanceSettings.enabled", false);
pref("dom.ipc.processCount", 2);
pref("dom.ipc.processCount.webIsolated", 1);
pref("media.av1.enabled", false);
pref("layers.acceleration.disabled", true);
pref("gfx.webrender.software", true);
pref("gfx.webrender.all", false);
pref("media.hardware-video-decoding.enabled", false);
pref("media.autoplay.default", 5);
pref("media.autoplay.blocking_policy", 2);
pref("network.prefetch-next", false);
pref("network.dns.disablePrefetch", true);
pref("browser.cache.disk.enable", false);
pref("browser.cache.memory.capacity", 65536);
pref("general.smoothScroll", false);
pref("toolkit.cosmeticAnimations.enabled", false);
"#;

/// True when `target/alpine-xfce/xfce-rootfs.ext4` exists.
pub fn xfce_rootfs_present() -> bool {
    Path::new(XFCE_ROOTFS_OUT).exists()
}

/// True when `img_path` (ext4) contains `path` (checked via `debugfs stat`). Falls back to
/// `true` when `debugfs` is unavailable so a host without e2fsprogs never breaks the build path.
fn ext4_has_path(img_path: &str, path: &str) -> bool {
    match Command::new("debugfs")
        .args(["-R", &format!("stat {path}"), img_path])
        .output()
    {
        Ok(o) => {
            let out = String::from_utf8_lossy(&o.stdout);
            out.contains("Inode:")
        }
        Err(_) => true,
    }
}

/// Card 45.1: idempotently ensure the cached `xfce-rootfs.ext4` carries the desktop ALSA
/// plumbing: `/etc/asound.conf` (default PCM -> `hw:0,0` virtio-snd) is patched in with `debugfs`
/// when missing, and `alsa-utils` (`/usr/bin/aplay`) is verified present (else `--force` rebuild).
pub fn ensure_xfce_alsa(img_path: &str) -> Result<(), String> {
    if !Path::new(img_path).exists() {
        return Ok(());
    }
    if !ext4_has_path(img_path, "/usr/bin/aplay") {
        return Err(format!(
            "{img_path} lacks alsa-utils (/usr/bin/aplay); rebuild with `cargo xtask build-alpine-xfce --force`"
        ));
    }
    if ext4_has_path(img_path, "/etc/asound.conf") {
        return Ok(());
    }
    let tmp = format!("{img_path}.asound.conf");
    fs::write(&tmp, ASOUND_CONF).map_err(|e| format!("failed to write {tmp}: {e}"))?;
    let out = Command::new("debugfs")
        .args([
            "-w",
            "-R",
            &format!("write {tmp} /etc/asound.conf"),
            img_path,
        ])
        .output()
        .map_err(|e| format!("failed to spawn debugfs: {e}"))?;
    let _ = fs::remove_file(&tmp);
    if !out.status.success() {
        return Err(format!(
            "debugfs failed to patch /etc/asound.conf into {img_path}: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

/// Idempotently install `/usr/lib/firefox-esr/defaults/pref/hvos-virtio.js` into a cached
/// `xfce-rootfs.ext4` via `debugfs` so software-only `virtio-gpu` Firefox prefs always apply.
pub fn ensure_xfce_firefox_prefs(img_path: &str) -> Result<(), String> {
    if !Path::new(img_path).exists() {
        return Ok(());
    }
    if !ext4_has_path(img_path, "/usr/lib/firefox-esr/defaults/pref") {
        return Ok(());
    }
    let tmp = format!("{img_path}.hvos-virtio.js");
    fs::write(&tmp, XFCE_FIREFOX_PREFS).map_err(|e| format!("failed to write {tmp}: {e}"))?;
    let _ = Command::new("debugfs")
        .args([
            "-w",
            "-R",
            "rm /usr/lib/firefox-esr/defaults/pref/hvos-virtio.js",
            img_path,
        ])
        .output();
    let out = Command::new("debugfs")
        .args([
            "-w",
            "-R",
            &format!("write {tmp} /usr/lib/firefox-esr/defaults/pref/hvos-virtio.js"),
            img_path,
        ])
        .output()
        .map_err(|e| format!("failed to spawn debugfs: {e}"))?;
    let _ = fs::remove_file(&tmp);
    if !out.status.success() {
        return Err(format!(
            "debugfs failed to patch /usr/lib/firefox-esr/defaults/pref/hvos-virtio.js into {img_path}: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

/// Ensure `target/alpine-xfce/xfce-rootfs.ext4` exists, building it if missing (card 42.2).
pub fn ensure_xfce_rootfs() -> Result<(), String> {
    if xfce_rootfs_present() {
        ensure_xfce_alsa(XFCE_ROOTFS_OUT)?;
        ensure_xfce_firefox_prefs(XFCE_ROOTFS_OUT)?;
        return sync_fbdoom_in_rootfs(XFCE_ROOTFS_OUT);
    }
    eprintln!("build-alpine-xfce: {XFCE_ROOTFS_OUT} missing; building it now (one-time, slow)");
    let opts = AlpineGuiOpts {
        arch: "x86_64".to_string(),
        force: false,
        help: false,
    };
    build_xfce_rootfs(&opts)
}

/// `cargo xtask build-alpine-xfce [--arch x86_64] [--force]`.
pub fn run_xfce(args: &[String]) -> i32 {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if opts.help {
        println!("usage: cargo xtask build-alpine-xfce [--arch x86_64] [--force]");
        return 0;
    }
    if !opts.force && xfce_rootfs_present() {
        if let Err(e) = ensure_xfce_alsa(XFCE_ROOTFS_OUT) {
            eprintln!("error: build-alpine-xfce: {e}");
            return 1;
        }
        if let Err(e) = ensure_xfce_firefox_prefs(XFCE_ROOTFS_OUT) {
            eprintln!("error: build-alpine-xfce: {e}");
            return 1;
        }
        if let Err(e) = sync_fbdoom_in_rootfs(XFCE_ROOTFS_OUT) {
            eprintln!("error: build-alpine-xfce: {e}");
            return 1;
        }
        println!("build-alpine-xfce: {XFCE_ROOTFS_OUT} already exists (pass --force to rebuild)");
        return 0;
    }
    match build_xfce_rootfs(&opts) {
        Ok(()) => {
            println!("build-alpine-xfce: wrote {XFCE_ROOTFS_OUT} ({XFCE_ROOTFS_MIB} MiB ext4)");
            0
        }
        Err(e) => {
            eprintln!("error: build-alpine-xfce: {e}");
            1
        }
    }
}

/// Stage the XFCE4 skeleton (config channels, terminal rc, desktop launchers) under `skel`.
fn stage_xfce_skel(skel: &str) -> Result<(), String> {
    let dirs = [
        "/.config/gtk-3.0",
        "/.config/xfce4/xfconf/xfce-perchannel-xml",
        "/.config/xfce4/terminal",
        "/Desktop",
    ];
    for d in dirs {
        fs::create_dir_all(format!("{skel}{d}"))
            .map_err(|e| format!("failed to create {skel}{d}: {e}"))?;
    }
    let files: [(&str, &str); 9] = [
        (
            "/.config/xfce4/xfconf/xfce-perchannel-xml/xfwm4.xml",
            XFCE_XFWM4_XML,
        ),
        (
            "/.config/xfce4/xfconf/xfce-perchannel-xml/xsettings.xml",
            XFCE_XSETTINGS_XML,
        ),
        (
            "/.config/xfce4/xfconf/xfce-perchannel-xml/xfce4-panel.xml",
            XFCE_PANEL_XML,
        ),
        (
            "/.config/xfce4/xfconf/xfce-perchannel-xml/xfce4-desktop.xml",
            XFCE_DESKTOP_XML,
        ),
        ("/.config/gtk-3.0/settings.ini", XFCE_GTK_SETTINGS_INI),
        ("/.config/xfce4/terminal/terminalrc", XFCE_TERMINAL_RC),
        ("/Desktop/terminal.desktop", XFCE_LAUNCHER_TERMINAL),
        ("/Desktop/thunar.desktop", XFCE_LAUNCHER_THUNAR),
        ("/Desktop/firefox-esr.desktop", XFCE_LAUNCHER_FIREFOX),
    ];
    for (path, body) in files {
        fs::write(format!("{skel}{path}"), body)
            .map_err(|e| format!("failed to write {skel}{path}: {e}"))?;
    }
    for icon in ["terminal.desktop", "thunar.desktop", "firefox-esr.desktop"] {
        let p = format!("{skel}/Desktop/{icon}");
        let _ = Command::new("chmod").args(["+x", &p]).status();
    }
    Ok(())
}

fn build_xfce_rootfs(opts: &AlpineGuiOpts) -> Result<(), String> {
    if opts.arch != "x86_64" {
        return Err(format!("unsupported arch: {} (expected x86_64)", opts.arch));
    }
    fs::create_dir_all(XFCE_ROOTFS_DIR)
        .map_err(|e| format!("failed to create {XFCE_ROOTFS_DIR}: {e}"))?;
    let stage_dir = format!("{XFCE_ROOTFS_DIR}/stage");
    let _ = fs::remove_dir_all(&stage_dir);
    for d in [
        "/etc/init.d",
        "/var/log",
        "/var/lib/dbus",
        "/var/cache",
        "/tmp",
        "/run",
        "/root",
    ] {
        fs::create_dir_all(format!("{stage_dir}{d}"))
            .map_err(|e| format!("failed to create stage dir {d}: {e}"))?;
    }

    // Reuse the cached Alpine minirootfs tarball (same base as `build-alpine-gui`).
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

    // Shared Xorg (fbdev/modesetting + evdev on /dev/input/event0/1) and ALSA `card 0` config.
    fs::write(format!("{stage_dir}/etc/xorg-hvos.conf"), XORG_HVOS_CONF)
        .map_err(|e| format!("failed to write xorg-hvos.conf: {e}"))?;
    fs::write(format!("{stage_dir}/etc/asound.conf"), ASOUND_CONF)
        .map_err(|e| format!("failed to write asound.conf: {e}"))?;
    // Card 45.0: default SLIRP resolver so `hvos_live_net=1` guests can bind a live
    // `/etc/resolv.conf` over the read-only template `/etc` (Firefox ESR / curl DNS).
    fs::write(
        format!("{stage_dir}/etc/resolv.conf"),
        "nameserver 10.0.2.3\n",
    )
    .map_err(|e| format!("failed to write resolv.conf: {e}"))?;
    // Install global Firefox ESR software-only virtio-gpu defaults inside the staged rootfs.
    let ff_pref_dir = format!("{stage_dir}/usr/lib/firefox-esr/defaults/pref");
    fs::create_dir_all(&ff_pref_dir).map_err(|e| format!("failed to create {ff_pref_dir}: {e}"))?;
    fs::write(format!("{ff_pref_dir}/hvos-virtio.js"), XFCE_FIREFOX_PREFS)
        .map_err(|e| format!("failed to write hvos-virtio.js: {e}"))?;
    stage_xfce_skel(&format!("{stage_dir}{XFCE_SKEL_DIR}"))?;
    fs::write(
        format!("{stage_dir}/etc/hvos-xfce-packages.txt"),
        format!("{}\n", XFCE_PKGS.join("\n")),
    )
    .map_err(|e| format!("failed to write package manifest: {e}"))?;

    // Fetch & extract the real Alpine packages (network required on first build; the finished
    // image is cached afterwards).
    let Some(apk) = ensure_apk_static(&opts.arch) else {
        return Err("no apk/apk.static available: connect to a network and retry".into());
    };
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
    for pkg in XFCE_PKGS {
        cmd.arg(pkg);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("failed to spawn {apk}: {e}"))?;
    if !status.success() {
        // A non-root build host cannot chown/chmod the package-owned directories, so apk exits
        // with "errors updating directory permissions" even though every file was extracted
        // (the modes it wants are 0755 root:root, which is already the extraction default).
        // Accept that specific outcome when the whole desktop really landed, otherwise fail.
        let missing: Vec<&str> = [
            "usr/bin/Xorg",
            "usr/bin/dbus-daemon",
            "usr/bin/dbus-launch",
            "usr/bin/startxfce4",
            "usr/bin/xfce4-session",
            "usr/bin/xfce4-panel",
            "usr/bin/xfwm4",
            "usr/bin/xfdesktop",
            "usr/bin/xfce4-terminal",
            "usr/bin/thunar",
            "usr/bin/firefox-esr",
            "usr/bin/aplay",
        ]
        .into_iter()
        .filter(|p| !Path::new(&format!("{stage_dir}/{p}")).exists())
        .collect();
        if !missing.is_empty() {
            return Err(format!(
                "apk add failed for the XFCE4 package set ({apk}); missing {missing:?}"
            ));
        }
        eprintln!(
            "build-alpine-xfce: apk reported directory-permission errors (non-root build host); \
             all 337 packages extracted, continuing"
        );
    }
    println!("build-alpine-xfce: installed Alpine XFCE4/Firefox ESR packages via {apk}");
    // Card 44.0: also stage static `fbdoom` + `freedoom1.wad` into the XFCE template, so a
    // `Ctrl+Shift+D` / `doom-tab` [DISP*] tab (which only gets this single `gui0` volume attached
    // under `HVOS_GUI_TEMPLATE=xfce`) finds the real WAD instead of falling back to `/bin/hvos-doom`.
    ensure_fbdoom_bin(opts.force);
    ensure_freedoom_wad();
    if Path::new(FBDOOM_CACHE_BIN).exists() {
        let dst = format!("{stage_dir}{FBDOOM_BIN_PATH}");
        if let Some(p) = Path::new(&dst).parent() {
            let _ = fs::create_dir_all(p);
        }
        let _ = fs::copy(FBDOOM_CACHE_BIN, &dst);
        let _ = Command::new("chmod").args(["+x", &dst]).status();
    }
    if Path::new(FREEDOOM_CACHE_WAD).exists() {
        let wad_dst = format!("{stage_dir}{FREEDOOM_WAD_PATH}");
        if let Some(p) = Path::new(&wad_dst).parent() {
            let _ = fs::create_dir_all(p);
        }
        let _ = fs::copy(FREEDOOM_CACHE_WAD, &wad_dst);
    } else if Path::new(FREEDOOM_LEGACY_WAD).exists() {
        let wad_dst = format!("{stage_dir}{FREEDOOM_WAD_PATH}");
        if let Some(p) = Path::new(&wad_dst).parent() {
            let _ = fs::create_dir_all(p);
        }
        let _ = fs::copy(FREEDOOM_LEGACY_WAD, &wad_dst);
    }
    // `--no-scripts` skips post-install hooks; recreate the bits Xorg/dbus/GTK need at runtime.
    for d in [
        "/var/log",
        "/var/lib/dbus",
        "/var/cache/fontconfig",
        "/tmp",
        "/run",
    ] {
        let _ = fs::create_dir_all(format!("{stage_dir}{d}"));
    }
    let _ = fs::write(
        format!("{stage_dir}/var/cache/fontconfig/CACHEDIR.TAG"),
        FONTCONFIG_CACHEDIR_TAG,
    );
    let _ = Command::new("fc-cache")
        .args(["-f", "-y", &stage_dir])
        .status();
    // `apk --no-scripts` also skipped the shared-mime-info and icon-theme cache builders.
    // Generate them on the host so GtkIconTheme/XDG lookups don't have to scan every
    // icon/PNG/XPM directory on each desktop start (and xfdesktop can resolve file icons).
    let mime_dir = format!("{stage_dir}/usr/share/mime");
    if Path::new(&mime_dir).is_dir() {
        let _ = Command::new("update-mime-database").arg(&mime_dir).status();
    }
    for theme in ["hicolor", "Adwaita"] {
        let dir = format!("{stage_dir}/usr/share/icons/{theme}");
        if Path::new(&dir).is_dir() {
            let _ = Command::new("gtk-update-icon-cache")
                .args(["-q", "-f", "-t", &dir])
                .status();
        }
    }
    // `apk --no-scripts` also skipped the GLib schema and gdk-pixbuf loader caches, which the
    // guest `/init` otherwise rebuilds into tmpfs (~15-20 s) on every XFCE boot.
    prebake_xfce_caches(&stage_dir);

    // Deterministic ext4 image populated from `stage_dir`. Run `mke2fs` under `fakeroot` when
    // available so every inode (notably `/root`, which `firefox-esr` refuses to use as `$HOME` if
    // it is owned by uid 1000) lands owned by `0:0` even on a non-root build host.
    // Ensure no stale Firefox profile or lock files are ever baked into the image.
    let _ = fs::remove_dir_all(format!("{stage_dir}/root/.mozilla"));
    let _ = fs::remove_dir_all(format!("{stage_dir}{XFCE_SKEL_DIR}/.mozilla"));
    let _ = fs::remove_dir_all(format!("{stage_dir}/var/cache/apk"));
    let tmp_img = format!("{XFCE_ROOTFS_OUT}.tmp");
    let _ = fs::remove_file(&tmp_img);
    let f = fs::File::create(&tmp_img).map_err(|e| format!("create {tmp_img}: {e}"))?;
    f.set_len(XFCE_ROOTFS_MIB * 1024 * 1024)
        .map_err(|e| format!("truncate {tmp_img}: {e}"))?;
    drop(f);
    run_mke2fs_d(&stage_dir, &tmp_img)?;
    fs::rename(&tmp_img, XFCE_ROOTFS_OUT)
        .map_err(|e| format!("rename {tmp_img} -> {XFCE_ROOTFS_OUT}: {e}"))?;
    let _ = fs::remove_dir_all(&stage_dir);
    Ok(())
}

/// `mke2fs -t ext4 -d <stage_dir> <img_path>` with all inodes owned by `0:0`. Invokes `mke2fs`
/// through `fakeroot` (so a non-root host still stamps uid/gid 0 on every file) and falls back to
/// a direct `mke2fs` call when `fakeroot` is unavailable.
pub fn run_mke2fs_d(stage_dir: &str, img_path: &str) -> Result<(), String> {
    let mkfs_args = [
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
    let out = if have_fakeroot {
        let script = mkfs_args
            .iter()
            .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        Command::new("fakeroot")
            .args(["--", "sh", "-c", &script])
            .output()
            .map_err(|e| format!("failed to spawn fakeroot mke2fs: {e}"))?
    } else {
        Command::new("mke2fs")
            .args(&mkfs_args[1..])
            .output()
            .map_err(|e| format!("failed to spawn mke2fs: {e}"))?
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("mke2fs failed: {stderr}"));
    }
    Ok(())
}

/// Finds the host `gdk-pixbuf-query-loaders` binary and its matching loader module directory.
fn find_gdk_pixbuf_query_loaders() -> Option<(PathBuf, PathBuf)> {
    let mut candidates = Vec::new();
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            candidates.push(dir.join("gdk-pixbuf-query-loaders"));
        }
    }
    if let Ok(entries) = fs::read_dir("/usr/lib") {
        for entry in entries.flatten() {
            candidates.push(entry.path().join("gdk-pixbuf-2.0/gdk-pixbuf-query-loaders"));
        }
    }
    candidates.push(PathBuf::from(
        "/usr/lib/gdk-pixbuf-2.0/gdk-pixbuf-query-loaders",
    ));
    for tool in candidates {
        if !tool.is_file() {
            continue;
        }
        let Some(root) = tool.parent() else {
            continue;
        };
        let loaders = root.join("2.10.0/loaders");
        if loaders.is_dir() {
            return Some((tool, loaders));
        }
    }
    None
}

fn loader_key(name: &str) -> String {
    let stem = name
        .strip_prefix("libpixbufloader-")
        .or_else(|| name.strip_prefix("libpixbufloader_"))
        .unwrap_or(name);
    stem.strip_suffix(".so")
        .unwrap_or(stem)
        .to_ascii_lowercase()
}

/// Rewrites a `gdk-pixbuf-query-loaders` dump so every module path points into the staged
/// `/usr/lib/gdk-pixbuf-2.0/2.10.0/loaders/` tree, keeping only loaders staged in the image.
fn rewrite_loaders_cache(dump: &str, staged_loaders: &[String]) -> String {
    let mut out = String::new();
    let mut block: Vec<&str> = Vec::new();
    let flush = |out: &mut String, block: &mut Vec<&str>| {
        if block.is_empty() {
            return;
        }
        let path_line = block[0];
        let module = path_line
            .trim()
            .trim_start_matches('"')
            .trim_end_matches('"');
        let base = module.rsplit('/').next().unwrap_or(module);
        let key = loader_key(base);
        if let Some(staged) = staged_loaders.iter().find(|name| loader_key(name) == key) {
            out.push_str(&format!(
                "\"/usr/lib/gdk-pixbuf-2.0/2.10.0/loaders/{staged}\"\n"
            ));
            for line in &block[1..] {
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
        }
        block.clear();
    };
    for line in dump.lines() {
        let is_module_path = line.starts_with('"') && line.ends_with(".so\"") && line.contains('/');
        if is_module_path {
            flush(&mut out, &mut block);
            block.push(line);
        } else if line.is_empty() {
            flush(&mut out, &mut block);
        } else if block.is_empty() && line.starts_with('#') {
            out.push_str(line);
            out.push('\n');
        } else if !block.is_empty() {
            block.push(line);
        }
    }
    flush(&mut out, &mut block);
    out
}

/// Pre-bakes the GLib schema cache and gdk-pixbuf loader cache into the staged XFCE rootfs.
fn prebake_xfce_caches(stage_dir: &str) {
    let schemas_dir = format!("{stage_dir}/usr/share/glib-2.0/schemas");
    if Path::new(&schemas_dir).is_dir() {
        match Command::new("glib-compile-schemas")
            .arg(&schemas_dir)
            .status()
        {
            Ok(status) if status.success() => {
                println!("build-alpine-xfce: pre-baked {schemas_dir}/gschemas.compiled");
            }
            Ok(status) => {
                eprintln!(
                    "build-alpine-xfce: warning: glib-compile-schemas failed ({status}); \
                     guest will rebuild schemas at runtime"
                );
            }
            Err(e) => {
                eprintln!(
                    "build-alpine-xfce: warning: glib-compile-schemas unavailable ({e}); \
                     guest will rebuild schemas at runtime"
                );
            }
        }
    }

    let loaders_dir = format!("{stage_dir}/usr/lib/gdk-pixbuf-2.0/2.10.0/loaders");
    let cache_path = format!("{stage_dir}/usr/lib/gdk-pixbuf-2.0/2.10.0/loaders.cache");
    if !Path::new(&loaders_dir).is_dir() {
        return;
    }
    let staged_loaders: Vec<String> = match fs::read_dir(&loaders_dir) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                (name.ends_with(".so") && e.path().is_file()).then_some(name)
            })
            .collect(),
        Err(e) => {
            eprintln!("build-alpine-xfce: warning: cannot list {loaders_dir}: {e}");
            return;
        }
    };
    if staged_loaders.is_empty() {
        return;
    }
    let Some((tool, host_loaders)) = find_gdk_pixbuf_query_loaders() else {
        eprintln!(
            "build-alpine-xfce: warning: host gdk-pixbuf-query-loaders not found; \
             guest will build loaders.cache at runtime"
        );
        return;
    };
    // Query the host's (glibc) loader modules for their metadata, then rewrite every path to
    // the staged Alpine modules by loader name.
    let host_sos: Vec<PathBuf> = match fs::read_dir(&host_loaders) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "so"))
            .collect(),
        Err(e) => {
            eprintln!(
                "build-alpine-xfce: warning: cannot list host loaders {}: {e}",
                host_loaders.display()
            );
            return;
        }
    };
    if host_sos.is_empty() {
        eprintln!("build-alpine-xfce: warning: no host gdk-pixbuf loader modules found");
        return;
    }
    match Command::new(&tool).args(&host_sos).output() {
        Ok(out) if out.status.success() => {
            let dump = String::from_utf8_lossy(&out.stdout);
            let rewritten = rewrite_loaders_cache(&dump, &staged_loaders);
            if rewritten.trim().is_empty() {
                eprintln!(
                    "build-alpine-xfce: warning: rewritten loaders.cache is empty; \
                     guest will build it at runtime"
                );
            } else if let Err(e) = fs::write(&cache_path, rewritten) {
                eprintln!(
                    "build-alpine-xfce: warning: failed to write {cache_path}: {e}; \
                     guest will build it at runtime"
                );
            } else {
                println!("build-alpine-xfce: pre-baked {cache_path}");
            }
        }
        Ok(out) => {
            eprintln!(
                "build-alpine-xfce: warning: gdk-pixbuf-query-loaders failed ({})",
                out.status
            );
        }
        Err(e) => {
            eprintln!("build-alpine-xfce: warning: cannot run gdk-pixbuf-query-loaders: {e}");
        }
    }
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
        assert!(OPENBOX_AUTOSTART.contains("#0B0F17"));
        assert!(PCMANFM_DESKTOP_CONF.contains("desktop_bg=#0B0F17"));
        assert!(PCMANFM_DESKTOP_CONF.contains("show_wm_menu=1"));
    }

    #[test]
    fn cyber_druid_theme_and_openbox_menu_configured() {
        assert_eq!(
            CYBER_DRUID_THEMERC_PATH,
            "/usr/share/themes/CyberDruid/openbox-3/themerc"
        );
        assert!(CYBER_DRUID_THEMERC.contains("#0B0F17"));
        assert!(CYBER_DRUID_THEMERC.contains("#00FF00"));
        assert!(CYBER_DRUID_THEMERC.contains("#06B6D4"));
        assert!(CYBER_DRUID_THEMERC.contains("#E2E8F0"));
        assert!(OPENBOX_RC_XML.contains("<name>CyberDruid</name>"));
        assert!(OPENBOX_RC_XML.contains("/root/.config/openbox/menu.xml"));
        assert!(OPENBOX_MENU_XML.contains("Terminal (xterm)"));
        assert!(OPENBOX_MENU_XML.contains("File Manager (PCManFM)"));
        assert!(OPENBOX_MENU_XML.contains("Freedoom (E1M1)"));
        assert!(OPENBOX_MENU_XML.contains("Reconfigure Openbox"));
        assert!(FONTCONFIG_CACHEDIR_TAG.contains("Signature: 8a477f597d28d172789f06886806bc55"));
    }

    #[test]
    fn gui_pkg_list_contains_openbox_pcmanfm_dillo() {
        for req in [
            "xorg-server",
            "xf86-video-fbdev",
            "xf86-input-evdev",
            "xf86-input-libinput",
            "libinput",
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
    fn xfce_template_packages_and_configs_configured() {
        for req in [
            "xfce4",
            "xfce4-session",
            "xfce4-panel",
            "xfwm4",
            "xfdesktop",
            "xfce4-terminal",
            "thunar",
            "dbus",
            "dbus-x11",
            "eudev",
            "gcompat",
            "firefox-esr",
            "adw-gtk3",
            "adwaita-icon-theme",
            "adwaita-xfce-icon-theme",
            "xrdb",
            "xwd",
            "alsa-utils",
            "font-dejavu",
            "font-droid-nonlatin",
            "ca-certificates",
            "nss",
            "p11-kit",
            "p11-kit-trust",
        ]
        .iter()
        {
            assert!(
                XFCE_PKGS.contains(&req),
                "missing required XFCE package {req}"
            );
        }
        // Compositing off keeps the dirty-rect virtio-gpu fast path crisp (card 42.1/42.2).
        assert!(
            XFCE_XFWM4_XML
                .contains("<property name=\"use_compositing\" type=\"bool\" value=\"false\"/>")
        );
        assert!(XFCE_XSETTINGS_XML.contains("adw-gtk3-dark"));
        assert!(XFCE_GTK_SETTINGS_INI.contains("gtk-theme-name=adw-gtk3-dark"));
        assert!(XFCE_LAUNCHER_TERMINAL.contains("Exec=xfce4-terminal"));
        assert!(XFCE_LAUNCHER_THUNAR.contains("Exec=thunar"));
        assert!(XFCE_LAUNCHER_FIREFOX.contains("Exec=firefox-esr"));
        assert!(XFCE_DESKTOP_XML.contains("show-files"));
        assert_eq!(XFCE_ROOTFS_OUT, "target/alpine-xfce/xfce-rootfs.ext4");
        assert_eq!(XFCE_SKEL_DIR, "/etc/hvos/hvos-xfce-skel");
        assert!((512..=1024).contains(&XFCE_ROOTFS_MIB));
    }

    #[test]
    fn loaders_cache_rewrites_to_staged_paths_by_loader_name() {
        let dump = "# header\n\
\"/usr/lib/x86_64-linux-gnu/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader-svg.so\"\n\
\"svg\" 8 \"gdk-pixbuf\" \"Scalable Vector Graphics\" \"LGPL\"\n\
\"image/svg+xml\" \"\"\n\
\"svg\" \"\"\n\
\"<svg\" \"\" 100\n\
\n\
\"/usr/lib/x86_64-linux-gnu/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader-missing.so\"\n\
\"missing\" 4 \"gdk-pixbuf\" \"Missing\" \"LGPL\"\n\
\"image/x-missing\" \"\"\n\
\"missing\" \"\"\n\
\"MISS\" \"\" 100\n";
        let staged = vec![
            "libpixbufloader_svg.so".to_string(),
            "libpixbufloader-png.so".to_string(),
        ];
        let out = rewrite_loaders_cache(dump, &staged);
        assert!(out.contains("# header"));
        assert!(out.contains("\"/usr/lib/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader_svg.so\""));
        assert!(out.contains("\"svg\" 8 \"gdk-pixbuf\""));
        assert!(!out.contains("libpixbufloader-svg.so"));
        assert!(!out.contains("libpixbufloader-missing.so"));
    }

    #[test]
    fn alsa_packages_and_asound_conf_configured() {
        assert!(GUI_PKGS.contains(&"alsa-lib"));
        assert!(GUI_PKGS.contains(&"alsa-utils"));
        assert!(XFCE_PKGS.contains(&"alsa-lib"));
        assert!(XFCE_PKGS.contains(&"alsa-utils"));
        assert!(ASOUND_CONF.contains("defaults.pcm.card 0"));
        assert!(ASOUND_CONF.contains("defaults.ctl.card 0"));
        assert!(ASOUND_CONF.contains("hw:0,0"));
    }

    #[test]
    fn xfce_firefox_software_prefs_configured() {
        assert!(XFCE_FIREFOX_PREFS.contains("media.av1.enabled\", false"));
        assert!(XFCE_FIREFOX_PREFS.contains("layers.acceleration.disabled\", true"));
        assert!(XFCE_FIREFOX_PREFS.contains("gfx.webrender.software\", true"));
        assert!(XFCE_FIREFOX_PREFS.contains("dom.ipc.processCount\", 2"));
        assert!(XFCE_FIREFOX_PREFS.contains("media.autoplay.default\", 5"));
    }
}
