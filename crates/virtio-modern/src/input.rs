//! virtio-input device pieces: the device-specific configuration space
//! (`struct virtio_input_config`) and the `struct virtio_input_event` wire format.

/// PCI device ID of the modern virtio-input device: 0x1040 + virtio type 18.
pub const PCI_DEVICE_ID: u16 = 0x1052;

pub const CFG_UNSET: u8 = 0x00;
pub const CFG_ID_NAME: u8 = 0x01;
pub const CFG_ID_SERIAL: u8 = 0x02;
pub const CFG_ID_DEVIDS: u8 = 0x03;
pub const CFG_PROP_BITS: u8 = 0x10;
pub const CFG_EV_BITS: u8 = 0x11;
pub const CFG_ABS_INFO: u8 = 0x12;

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;
pub const EV_LED: u16 = 0x11;
pub const SYN_REPORT: u16 = 0;
pub const KEY_ESC: u16 = 1;
/// Range of Linux `KEY_*` codes advertised in the `EV_KEY` bitmap.
pub const KEY_FIRST: u16 = 1;
pub const KEY_LAST: u16 = 127;
pub const KEY_ENTER: u16 = 28;
pub const KEY_SPACE: u16 = 57;
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;
pub const REL_X: u16 = 0x00;
pub const REL_Y: u16 = 0x01;
pub const REL_WHEEL: u16 = 0x08;
pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
/// Range of the absolute pointer axes: `0..=ABS_MAX` spans the whole domain viewport.
pub const ABS_MIN: i32 = 0;
pub const ABS_MAX: i32 = 32767;
pub const LED_CAPSL: u16 = 1;
pub const BUS_VIRTUAL: u16 = 0x06;

/// Device name reported through `CFG_ID_NAME`.
pub const NAME: &[u8] = b"hvos virtio keyboard";
/// Device name of the dedicated relative pointer virtio-input function.
pub const POINTER_NAME: &[u8] = b"hvos virtio pointer";

/// Size of `struct virtio_input_event` in bytes.
pub const EVENT_LEN: usize = 8;

/// Offset of the data union inside `struct virtio_input_config` (select, subsel, size, 5 reserved).
pub const CFG_DATA_OFF: u32 = 8;
const CFG_DATA_LEN: usize = 128;

/// `struct virtio_input_event`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputEvent {
    pub ty: u16,
    pub code: u16,
    pub value: i32,
}

impl InputEvent {
    pub const fn new(ty: u16, code: u16, value: i32) -> Self {
        Self { ty, code, value }
    }

    pub fn to_bytes(self) -> [u8; EVENT_LEN] {
        let mut b = [0u8; EVENT_LEN];
        b[0..2].copy_from_slice(&self.ty.to_le_bytes());
        b[2..4].copy_from_slice(&self.code.to_le_bytes());
        b[4..8].copy_from_slice(&self.value.to_le_bytes());
        b
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < EVENT_LEN {
            return None;
        }
        Some(Self {
            ty: u16::from_le_bytes([b[0], b[1]]),
            code: u16::from_le_bytes([b[2], b[3]]),
            value: i32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        })
    }
}

/// The synthetic Enter press: key down, sync, key up, sync.
pub const ENTER_SEQUENCE: [InputEvent; 4] = [
    InputEvent::new(EV_KEY, KEY_ENTER, 1),
    InputEvent::new(EV_SYN, SYN_REPORT, 0),
    InputEvent::new(EV_KEY, KEY_ENTER, 0),
    InputEvent::new(EV_SYN, SYN_REPORT, 0),
];

/// Pointer op for `Hc::DomSendInput`: move only (`ABS_X`, `ABS_Y`, `SYN_REPORT`).
pub const PTR_MOVE: u64 = 0;
/// Pointer op: move + `BTN_LEFT` pressed (value 1) + `SYN_REPORT`.
pub const PTR_PRESS: u64 = 1;
/// Pointer op: move + `BTN_LEFT` released (value 0) + `SYN_REPORT`.
pub const PTR_RELEASE: u64 = 2;
/// Pointer op (relative pointer function): `rdi = dx`, `rsi = dy` (two's complement i32).
pub const PTR_REL: u64 = 5;
/// Pointer op (relative pointer function): press button `rdi` (`BTN_LEFT/RIGHT/MIDDLE`).
pub const PTR_BTN_PRESS: u64 = 6;
/// Pointer op (relative pointer function): release button `rdi` (`BTN_LEFT/RIGHT/MIDDLE`).
pub const PTR_BTN_RELEASE: u64 = 7;

/// Events for a relative pointer move `(dx, dy)` (`REL_X`, `REL_Y`, `SYN_REPORT`).
pub fn pointer_rel_events(dx: i32, dy: i32) -> ([InputEvent; 4], usize) {
    let sync = InputEvent::new(EV_SYN, SYN_REPORT, 0);
    (
        [
            InputEvent::new(EV_REL, REL_X, dx),
            InputEvent::new(EV_REL, REL_Y, dy),
            sync,
            sync,
        ],
        3,
    )
}

/// Events for a relative pointer button transition (`EV_KEY` + `SYN_REPORT`), or `None` when
/// `code` is not one of the advertised buttons.
pub fn pointer_button_events(code: u16, down: bool) -> Option<[InputEvent; 2]> {
    if !matches!(code, BTN_LEFT | BTN_RIGHT | BTN_MIDDLE) {
        return None;
    }
    Some([
        InputEvent::new(EV_KEY, code, i32::from(down)),
        InputEvent::new(EV_SYN, SYN_REPORT, 0),
    ])
}

/// Event packet for one pointer op at normalized `(x, y)` (clamped to `0..=ABS_MAX`).
/// Returns the events and how many of them are used, or `None` for an unknown op.
pub fn pointer_events(x: i32, y: i32, op: u64) -> Option<([InputEvent; 4], usize)> {
    let (x, y) = (x.clamp(ABS_MIN, ABS_MAX), y.clamp(ABS_MIN, ABS_MAX));
    let sync = InputEvent::new(EV_SYN, SYN_REPORT, 0);
    let (ax, ay) = (
        InputEvent::new(EV_ABS, ABS_X, x),
        InputEvent::new(EV_ABS, ABS_Y, y),
    );
    match op {
        PTR_MOVE => Some(([ax, ay, sync, sync], 3)),
        PTR_PRESS => Some(([ax, ay, InputEvent::new(EV_KEY, BTN_LEFT, 1), sync], 4)),
        PTR_RELEASE => Some(([ax, ay, InputEvent::new(EV_KEY, BTN_LEFT, 0), sync], 4)),
        _ => None,
    }
}

/// Translate host screen coordinates into the normalized `0..=ABS_MAX` tablet coordinates of a
/// domain whose scanout is shown in `viewport = (x, y, w, h)`. `None` outside the rectangle
/// (or for an empty one). The first pixel maps to 0 and the last to `ABS_MAX`.
pub fn screen_to_viewport_abs(
    sx: i32,
    sy: i32,
    viewport: (u32, u32, u32, u32),
) -> Option<(i32, i32)> {
    let (vx, vy, w, h) = viewport;
    let (dx, dy) = (i64::from(sx) - i64::from(vx), i64::from(sy) - i64::from(vy));
    if dx < 0 || dy < 0 || dx >= i64::from(w) || dy >= i64::from(h) {
        return None;
    }
    let norm = |d: i64, len: u32| -> i32 {
        if len <= 1 {
            0
        } else {
            let span = i64::from(len) - 1;
            ((d * i64::from(ABS_MAX) + span / 2) / span) as i32
        }
    };
    Some((norm(dx, w), norm(dy, h)))
}

/// Compositor focus rule: with no focused domain (`focused == u32::MAX`) input is ungated;
/// otherwise only the focused domain may receive events.
pub const fn focus_allows(focused: u32, dom: u32) -> bool {
    focused == u32::MAX || focused == dom
}

// ---- Host PS/2 (i8042) bridge, card 17.1 -------------------------------------------------
// Pure and allocation-free: dom0 includes this file by path (see shell.rs).

pub const KEY_1: u16 = 2;
pub const KEY_2: u16 = 3;
pub const KEY_3: u16 = 4;
pub const KEY_4: u16 = 5;
pub const KEY_TAB: u16 = 15;
pub const KEY_Q: u16 = 16;
pub const KEY_W: u16 = 17;
pub const KEY_E: u16 = 18;
pub const KEY_T: u16 = 20;
pub const KEY_LEFTALT: u16 = 56;
pub const KEY_RIGHTALT: u16 = 100;
pub const KEY_LEFTCTRL: u16 = 29;
pub const KEY_RIGHTCTRL: u16 = 97;
pub const KEY_F1: u16 = 59;
pub const KEY_F2: u16 = 60;

/// Host screen size the cursor is clamped to.
pub const SCREEN_W: i32 = 1280;
pub const SCREEN_H: i32 = 800;

/// `Hc::DomSendInput` ops that inject one key event (`rdi` = Linux `KEY_*` code).
pub const KEY_PRESS: u64 = 3;
pub const KEY_RELEASE: u64 = 4;

/// Packet for one key press/release: `EV_KEY` + `SYN_REPORT`.
pub fn key_events(code: u16, down: bool) -> [InputEvent; 2] {
    [
        InputEvent::new(EV_KEY, code, i32::from(down)),
        InputEvent::new(EV_SYN, SYN_REPORT, 0),
    ]
}

/// One decoded key transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: u16,
    pub down: bool,
}

/// Linux `KEY_*` code for an extended (`0xE0`-prefixed) Set-1 make code (0 = unmapped).
fn ext_key(code: u8) -> u16 {
    match code {
        0x1C => 96,  // KEY_KPENTER
        0x1D => 97,  // KEY_RIGHTCTRL
        0x35 => 98,  // KEY_KPSLASH
        0x37 => 99,  // KEY_SYSRQ (print screen)
        0x38 => 100, // KEY_RIGHTALT
        0x47 => 102, // KEY_HOME
        0x48 => 103, // KEY_UP
        0x49 => 104, // KEY_PAGEUP
        0x4B => 105, // KEY_LEFT
        0x4D => 106, // KEY_RIGHT
        0x4F => 107, // KEY_END
        0x50 => 108, // KEY_DOWN
        0x51 => 109, // KEY_PAGEDOWN
        0x52 => 110, // KEY_INSERT
        0x53 => 111, // KEY_DELETE
        0x5B => 125, // KEY_LEFTMETA
        0x5C => 126, // KEY_RIGHTMETA
        0x5D => 127, // KEY_COMPOSE
        _ => 0,
    }
}

/// Linux `KEY_*` code for a plain Set-1 make code. `0x01..=0x58` coincide with the Linux
/// numbering except for the three codes the controller never sends for real keys.
fn plain_key(code: u8) -> u16 {
    match code {
        0x01..=0x53 | 0x57 | 0x58 => u16::from(code),
        0x56 => 86, // KEY_102ND
        _ => 0,
    }
}

/// Set-1 scancode stream -> key transitions. Handles break codes (bit 7), the `0xE0`
/// extended prefix and swallows the `0xE1` Pause sequence (5 more bytes).
#[derive(Debug, Clone, Copy, Default)]
pub struct Set1Decoder {
    ext: bool,
    skip: u8,
}

impl Set1Decoder {
    pub const fn new() -> Self {
        Self {
            ext: false,
            skip: 0,
        }
    }

    pub fn feed(&mut self, b: u8) -> Option<KeyEvent> {
        if self.skip > 0 {
            self.skip -= 1;
            return None;
        }
        match b {
            0xE0 => {
                self.ext = true;
                return None;
            }
            0xE1 => {
                self.skip = 5;
                return None;
            }
            _ => {}
        }
        let ext = core::mem::take(&mut self.ext);
        let down = b & 0x80 == 0;
        let make = b & 0x7F;
        let code = if ext { ext_key(make) } else { plain_key(make) };
        if code == 0 {
            return None;
        }
        Some(KeyEvent { code, down })
    }
}

/// What the compositor does with a key transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// Not a hotkey: forward to the focused domain.
    Forward(KeyEvent),
    /// Focus window slot `n` (`F1` = 0, `F2` = 1); never forwarded.
    Focus(usize),
    /// `Alt+Tab`: focus the next window slot; never forwarded.
    Cycle,
    /// `Ctrl+Alt+Q`: leave the live desktop; the Q make/break never reach a guest.
    Exit,
    /// `Ctrl+Shift+Q`: cleanly exit the tabbed desktop back to `dom0>` (never forwarded).
    QuitDesktop,
    /// `Ctrl+Shift+E`: shut down the tabbed desktop and tear the session down (never forwarded).
    ShutdownDesktop,
    /// `Ctrl+Shift+C`: pull focused domain's clipboard into `dom0` global staging buffer.
    ClipCopy,
    /// `Ctrl+Shift+V`: push `dom0` global staging clipboard into focused domain (one-shot).
    ClipPaste,
    /// `Ctrl+Shift+X`: immediately zero the hypervisor global clipboard and per-domain staging
    /// buffers (`Hc::DomClipboardOp` `CLIP_OP_WIPE`, card 37.1).
    ClipWipe,
    /// `Ctrl+1..4`: switch focus to the Nth active tab (1-based: `1..=4`).
    TabSelect(u8),
    /// `Ctrl+Tab`: toggle between `Tabbed` (maximized) and `Split` (side-by-side) view modes.
    ToggleViewMode,
    /// `Ctrl+T`: open a new AppVM tab in `dom0`.
    TabNew,
    /// `Ctrl+Shift+T`: open an instant pre-warmed disposable AppVM tab (`@dispvm`).
    DispTabNew,
    /// `Ctrl+Shift+D`: open a dedicated `fbDOOM` tab (`doom-tab`, card 30.2).
    DoomTabNew,
    /// `Ctrl+N`: open the centered Cyber-Druid `[+ TAB]` launcher overlay (card 34.2).
    TabLauncher,
    /// `Ctrl+W`: close the currently focused AppVM tab in `dom0`.
    TabClose,
    /// `Ctrl+Shift+N` / `Ctrl+Shift+P`: toggle `sys-vpn` (`vpn-up` / `vpn-down`) live from the top bar (card 45.2).
    VpnToggle,
    /// `Ctrl+Shift+B`: open a new `debian-13` (`glibc`) AppVM tab (card 45.2).
    DebTabNew,
    /// `Ctrl+Shift+U`: toggle `sys-usb` primary token (`1:2`) attachment on the active tab (card 45.2).
    UsbToggle,
    /// `Ctrl+Shift+M`: toggle global audio mixer mute (`AUDIO_MIX_OP_TOGGLE_MUTE`, card 45.2).
    AudioMuteToggle,
    /// The release of a hotkey that was handled by dom0; dropped.
    Swallow,
}

/// Global hotkey interception. `F1`/`F2`, `Alt+Tab`, `Ctrl+Alt+Q`, and `Ctrl+Shift+C/V` are
/// consumed together with their releases, so guests never see them.
#[derive(Debug, Clone, Copy, Default)]
pub struct Hotkeys {
    alt: u8,
    ctrl: u8,
    shift: u8,
    swallowed: u128,
}

impl Hotkeys {
    pub const fn new() -> Self {
        Self {
            alt: 0,
            ctrl: 0,
            shift: 0,
            swallowed: 0,
        }
    }

    pub fn on_key(&mut self, ev: KeyEvent) -> KeyAction {
        const KEY_LEFTSHIFT: u16 = 42;
        const KEY_RIGHTSHIFT: u16 = 54;
        const KEY_P: u16 = 25;
        const KEY_D: u16 = 32;
        const KEY_C: u16 = 46;
        const KEY_V: u16 = 47;
        const KEY_B: u16 = 48;
        const KEY_N: u16 = 49;
        const KEY_M: u16 = 50;
        const KEY_U: u16 = 22;
        const KEY_X: u16 = 45;
        let bit = if ev.code < 128 { 1u128 << ev.code } else { 0 };
        match ev.code {
            KEY_LEFTALT => self.alt = (self.alt & !1) | u8::from(ev.down),
            KEY_RIGHTALT => self.alt = (self.alt & !2) | (u8::from(ev.down) << 1),
            KEY_LEFTCTRL => self.ctrl = (self.ctrl & !1) | u8::from(ev.down),
            KEY_RIGHTCTRL => self.ctrl = (self.ctrl & !2) | (u8::from(ev.down) << 1),
            KEY_LEFTSHIFT => self.shift = (self.shift & !1) | u8::from(ev.down),
            KEY_RIGHTSHIFT => self.shift = (self.shift & !2) | (u8::from(ev.down) << 1),
            _ => {}
        }
        if !ev.down {
            if self.swallowed & bit != 0 {
                self.swallowed &= !bit;
                return KeyAction::Swallow;
            }
            return KeyAction::Forward(ev);
        }
        let action = match ev.code {
            KEY_F1 => KeyAction::Focus(0),
            KEY_F2 => KeyAction::Focus(1),
            KEY_TAB if self.alt != 0 => KeyAction::Cycle,
            KEY_TAB if self.ctrl != 0 && self.alt == 0 && self.shift == 0 => {
                KeyAction::ToggleViewMode
            }
            KEY_1 if self.ctrl != 0 && self.alt == 0 && self.shift == 0 => KeyAction::TabSelect(1),
            KEY_2 if self.ctrl != 0 && self.alt == 0 && self.shift == 0 => KeyAction::TabSelect(2),
            KEY_3 if self.ctrl != 0 && self.alt == 0 && self.shift == 0 => KeyAction::TabSelect(3),
            KEY_4 if self.ctrl != 0 && self.alt == 0 && self.shift == 0 => KeyAction::TabSelect(4),
            KEY_T if self.ctrl != 0 && self.alt == 0 && self.shift == 0 => KeyAction::TabNew,
            KEY_T if self.ctrl != 0 && self.alt == 0 && self.shift != 0 => KeyAction::DispTabNew,
            KEY_D if self.ctrl != 0 && self.alt == 0 && self.shift != 0 => KeyAction::DoomTabNew,
            KEY_N if self.ctrl != 0 && self.alt == 0 && self.shift == 0 => KeyAction::TabLauncher,
            KEY_N | KEY_P if self.ctrl != 0 && self.alt == 0 && self.shift != 0 => {
                KeyAction::VpnToggle
            }
            KEY_B if self.ctrl != 0 && self.alt == 0 && self.shift != 0 => KeyAction::DebTabNew,
            KEY_U if self.ctrl != 0 && self.alt == 0 && self.shift != 0 => KeyAction::UsbToggle,
            KEY_M if self.ctrl != 0 && self.alt == 0 && self.shift != 0 => {
                KeyAction::AudioMuteToggle
            }
            KEY_W if self.ctrl != 0 && self.alt == 0 && self.shift == 0 => KeyAction::TabClose,
            KEY_Q if self.alt != 0 && self.ctrl != 0 => KeyAction::Exit,
            KEY_Q if self.ctrl != 0 && self.shift != 0 && self.alt == 0 => KeyAction::QuitDesktop,
            KEY_E if self.ctrl != 0 && self.shift != 0 && self.alt == 0 => {
                KeyAction::ShutdownDesktop
            }
            KEY_C if self.ctrl != 0 && self.shift != 0 => KeyAction::ClipCopy,
            KEY_V if self.ctrl != 0 && self.shift != 0 => KeyAction::ClipPaste,
            KEY_X if self.ctrl != 0 && self.shift != 0 => KeyAction::ClipWipe,
            _ => return KeyAction::Forward(ev),
        };
        self.swallowed |= bit;
        action
    }
}

/// One decoded 3-byte PS/2 mouse packet (`dy` is positive when the mouse moves up).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MousePacket {
    pub dx: i32,
    pub dy: i32,
    pub left: bool,
    pub right: bool,
    pub middle: bool,
}

/// Packet assembler: `[flags, dx, dy]`. Bit 3 of `flags` is always set, which resyncs the
/// stream after a lost byte; packets flagged X/Y overflow are dropped.
#[derive(Debug, Clone, Copy, Default)]
pub struct MouseDecoder {
    buf: [u8; 3],
    n: usize,
}

impl MouseDecoder {
    pub const fn new() -> Self {
        Self { buf: [0; 3], n: 0 }
    }

    pub fn feed(&mut self, b: u8) -> Option<MousePacket> {
        if self.n == 0 && b & 0x08 == 0 {
            return None;
        }
        self.buf[self.n] = b;
        self.n += 1;
        if self.n < 3 {
            return None;
        }
        self.n = 0;
        let [f, x, y] = self.buf;
        if f & 0xC0 != 0 {
            return None;
        }
        let dx = i32::from(x) - ((i32::from(f) << 4) & 0x100);
        let dy = i32::from(y) - ((i32::from(f) << 3) & 0x100);
        Some(MousePacket {
            dx,
            dy,
            left: f & 1 != 0,
            right: f & 2 != 0,
            middle: f & 4 != 0,
        })
    }
}

/// Encodes a packet (the inverse of [`MouseDecoder`]); used by the simulated host in dom0.
pub fn mouse_bytes(dx: i32, dy: i32, left: bool) -> [u8; 3] {
    let (dx, dy) = (dx.clamp(-256, 255), dy.clamp(-256, 255));
    let f = 0x08 | u8::from(left) | (u8::from(dx < 0) << 4) | (u8::from(dy < 0) << 5);
    [f, dx as u8, dy as u8]
}

/// Host screen cursor, always inside `0..SCREEN_W` x `0..SCREEN_H`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub x: i32,
    pub y: i32,
}

impl Cursor {
    pub const fn centered() -> Self {
        Self {
            x: SCREEN_W / 2,
            y: SCREEN_H / 2,
        }
    }

    /// Cursor centered inside an arbitrary `max_w` x `max_h` host framebuffer.
    pub const fn centered_in(max_w: i32, max_h: i32) -> Self {
        Self {
            x: if max_w > 0 { max_w / 2 } else { SCREEN_W / 2 },
            y: if max_h > 0 { max_h / 2 } else { SCREEN_H / 2 },
        }
    }

    /// Moves by a PS/2 packet (screen `y` grows downwards, so `dy` is subtracted).
    pub fn apply(&mut self, p: &MousePacket) {
        self.apply_in(p, SCREEN_W, SCREEN_H);
    }

    /// Moves by a PS/2 packet clamped to `0..max_w` x `0..max_h`.
    pub fn apply_in(&mut self, p: &MousePacket, max_w: i32, max_h: i32) {
        let w = if max_w > 0 { max_w } else { SCREEN_W };
        let h = if max_h > 0 { max_h } else { SCREEN_H };
        self.x = (self.x + p.dx).clamp(0, w - 1);
        self.y = (self.y - p.dy).clamp(0, h - 1);
    }
}

/// Answer of the device for one (select, subsel) pair: `size` valid bytes in `data`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CfgReply {
    pub size: u8,
    pub data: [u8; CFG_DATA_LEN],
}

fn bitmap(bits: &[u16]) -> CfgReply {
    let mut r = CfgReply {
        size: 0,
        data: [0; CFG_DATA_LEN],
    };
    for &b in bits {
        let i = (b / 8) as usize;
        r.data[i] |= 1 << (b % 8);
        r.size = r.size.max(i as u8 + 1);
    }
    r
}

/// `EV_KEY` capabilities: Linux `KEY_*` codes `1..=127` (full US-QWERTY, modifiers,
/// navigation) plus `BTN_LEFT` and `BTN_RIGHT`.
fn key_bitmap() -> CfgReply {
    let mut r = bitmap(&[BTN_LEFT, BTN_RIGHT]);
    for code in KEY_FIRST..=KEY_LAST {
        r.data[(code / 8) as usize] |= 1 << (code % 8);
    }
    r
}

/// Reply for `select`/`subsel`; size 0 means "not supported".
pub fn config_reply(select: u8, subsel: u8) -> CfgReply {
    let mut r = CfgReply {
        size: 0,
        data: [0; CFG_DATA_LEN],
    };
    match select {
        CFG_ID_NAME => {
            r.data[..NAME.len()].copy_from_slice(NAME);
            r.size = NAME.len() as u8;
        }
        CFG_ID_DEVIDS => {
            // struct virtio_input_devids: bustype, vendor, product, version (u16 each).
            for (i, v) in [BUS_VIRTUAL, 0x1AF4, 0x0001, 0x0001]
                .into_iter()
                .enumerate()
            {
                r.data[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
            }
            r.size = 8;
        }
        CFG_EV_BITS => match subsel as u16 {
            // Supported event types (EV_SYN + EV_KEY, plus EV_LED for the host -> guest status path).
            EV_SYN => return bitmap(&[EV_SYN, EV_KEY, EV_ABS, EV_LED]),
            EV_KEY => return key_bitmap(),
            EV_ABS => return bitmap(&[ABS_X, ABS_Y]),
            EV_LED => return bitmap(&[LED_CAPSL]),
            _ => {}
        },
        CFG_ABS_INFO if subsel as u16 == ABS_X || subsel as u16 == ABS_Y => {
            // struct virtio_input_absinfo: min, max, fuzz, flat, res (u32 each).
            for (i, v) in [ABS_MIN, ABS_MAX, 0, 0, 0].into_iter().enumerate() {
                r.data[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
            }
            r.size = 20;
        }
        _ => {}
    }
    r
}

/// Device-specific config reply for the dedicated relative pointer virtio-input function:
/// `EV_SYN` + `EV_KEY` (`BTN_LEFT/RIGHT/MIDDLE`) + `EV_REL` (`REL_X/REL_Y/REL_WHEEL`).
pub fn pointer_config_reply(select: u8, subsel: u8) -> CfgReply {
    let mut r = CfgReply {
        size: 0,
        data: [0; CFG_DATA_LEN],
    };
    match select {
        CFG_ID_NAME => {
            r.data[..POINTER_NAME.len()].copy_from_slice(POINTER_NAME);
            r.size = POINTER_NAME.len() as u8;
        }
        CFG_ID_DEVIDS => {
            for (i, v) in [BUS_VIRTUAL, 0x1AF4, 0x0002, 0x0001]
                .into_iter()
                .enumerate()
            {
                r.data[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
            }
            r.size = 8;
        }
        CFG_EV_BITS => match subsel as u16 {
            EV_SYN => return bitmap(&[EV_SYN, EV_KEY, EV_REL]),
            EV_KEY => return bitmap(&[BTN_LEFT, BTN_RIGHT, BTN_MIDDLE]),
            EV_REL => return bitmap(&[REL_X, REL_Y, REL_WHEEL]),
            _ => {}
        },
        _ => {}
    }
    r
}

/// Byte `off` of the device-specific config region given the current selectors.
pub fn config_byte(select: u8, subsel: u8, off: u32) -> u8 {
    match off {
        0 => select,
        1 => subsel,
        2 => config_reply(select, subsel).size,
        CFG_DATA_OFF..=0xFF => {
            let i = (off - CFG_DATA_OFF) as usize;
            config_reply(select, subsel)
                .data
                .get(i)
                .copied()
                .unwrap_or(0)
        }
        _ => 0,
    }
}

/// Byte `off` of the pointer function's device-specific config region.
pub fn pointer_config_byte(select: u8, subsel: u8, off: u32) -> u8 {
    match off {
        0 => select,
        1 => subsel,
        2 => pointer_config_reply(select, subsel).size,
        CFG_DATA_OFF..=0xFF => {
            let i = (off - CFG_DATA_OFF) as usize;
            pointer_config_reply(select, subsel)
                .data
                .get(i)
                .copied()
                .unwrap_or(0)
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn focus_rule() {
        assert!(focus_allows(u32::MAX, 3));
        assert!(focus_allows(3, 3));
        assert!(!focus_allows(3, 4));
    }

    #[test]
    fn event_roundtrip_is_8_bytes_le() {
        let e = InputEvent::new(EV_KEY, KEY_ENTER, -1);
        let b = e.to_bytes();
        assert_eq!(b, [1, 0, 28, 0, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(InputEvent::from_bytes(&b), Some(e));
        assert_eq!(InputEvent::from_bytes(&b[..7]), None);
    }

    #[test]
    fn sequence_is_press_sync_release_sync() {
        let v: [(u16, u16, i32); 4] = ENTER_SEQUENCE.map(|e| (e.ty, e.code, e.value));
        assert_eq!(v, [(1, 28, 1), (0, 0, 0), (1, 28, 0), (0, 0, 0)]);
    }

    #[test]
    fn name_and_devids() {
        let r = config_reply(CFG_ID_NAME, 0);
        assert_eq!(&r.data[..r.size as usize], NAME);
        let d = config_reply(CFG_ID_DEVIDS, 0);
        assert_eq!(d.size, 8);
        assert_eq!(&d.data[..2], &BUS_VIRTUAL.to_le_bytes());
        assert_eq!(config_reply(CFG_ID_SERIAL, 0).size, 0);
    }

    #[test]
    fn ev_bits() {
        let k = config_reply(CFG_EV_BITS, EV_KEY as u8);
        assert_eq!(k.size, (BTN_LEFT / 8 + 1) as u8); // highest key BTN_LEFT -> byte 34
        assert_ne!(k.data[(BTN_LEFT / 8) as usize] & (1 << (BTN_LEFT % 8)), 0);
        assert_ne!(k.data[(KEY_ENTER / 8) as usize] & (1 << (KEY_ENTER % 8)), 0);
        let t = config_reply(CFG_EV_BITS, 0);
        assert_eq!(t.data[0] & 0b11, 0b11);
        assert_ne!(t.data[0] & (1 << EV_ABS), 0);
        assert_eq!(config_reply(CFG_EV_BITS, 2).size, 0); // no EV_REL
        assert_eq!(config_reply(CFG_UNSET, 0).size, 0);
    }

    #[test]
    fn abs_axes_and_info() {
        let a = config_reply(CFG_EV_BITS, EV_ABS as u8);
        assert_eq!(a.size, 1);
        assert_eq!(a.data[0], 0b11);
        for axis in [ABS_X, ABS_Y] {
            let i = config_reply(CFG_ABS_INFO, axis as u8);
            assert_eq!(i.size, 20);
            assert_eq!(&i.data[0..4], &0i32.to_le_bytes());
            assert_eq!(&i.data[4..8], &32767i32.to_le_bytes());
            assert_eq!(&i.data[8..20], &[0u8; 12]);
        }
        assert_eq!(config_reply(CFG_ABS_INFO, 2).size, 0);
    }

    #[test]
    fn mapper_corners_center_and_outside() {
        let vp = (40, 60, 580, 680);
        assert_eq!(screen_to_viewport_abs(40, 60, vp), Some((0, 0)));
        assert_eq!(screen_to_viewport_abs(619, 739, vp), Some((32767, 32767)));
        let (cx, cy) = screen_to_viewport_abs(330, 400, vp).unwrap();
        assert!((16000..17000).contains(&cx) && (16000..17000).contains(&cy));
        assert_eq!(screen_to_viewport_abs(39, 100, vp), None);
        assert_eq!(screen_to_viewport_abs(100, 59, vp), None);
        assert_eq!(screen_to_viewport_abs(620, 100, vp), None);
        assert_eq!(screen_to_viewport_abs(100, 740, vp), None);
        assert_eq!(screen_to_viewport_abs(-5, -5, vp), None);
        assert_eq!(screen_to_viewport_abs(0, 0, (0, 0, 0, 10)), None);
        assert_eq!(screen_to_viewport_abs(5, 5, (5, 5, 1, 1)), Some((0, 0)));
    }

    #[test]
    fn mapper_is_monotonic_and_in_range() {
        let vp = (20, 60, 600, 680);
        let mut last = -1;
        for sx in 20..620 {
            let (x, _) = screen_to_viewport_abs(sx, 60, vp).unwrap();
            assert!((0..=32767).contains(&x) && x > last);
            last = x;
        }
    }

    #[test]
    fn mapper_tabbed_1264x752_and_split_600x752_no_drift() {
        let tabbed = (8, 40, 1264, 752);
        // Top tab bar (y < 40) and margins are excluded.
        assert_eq!(screen_to_viewport_abs(100, 31, tabbed), None);
        assert_eq!(screen_to_viewport_abs(100, 39, tabbed), None);
        assert_eq!(screen_to_viewport_abs(7, 40, tabbed), None);
        // Exact corners map to 0..=32767.
        assert_eq!(screen_to_viewport_abs(8, 40, tabbed), Some((0, 0)));
        assert_eq!(
            screen_to_viewport_abs(1271, 791, tabbed),
            Some((32767, 32767))
        );
        // Round-trip every pixel across 1264x752 with 0 px drift.
        for &(sx, sy) in &[(8, 40), (320, 200), (640, 416), (1000, 650), (1271, 791)] {
            let (ax, ay) = screen_to_viewport_abs(sx, sy, tabbed).unwrap();
            let rx = 8 + ((i64::from(ax) * 1263 + 16383) / 32767) as i32;
            let ry = 40 + ((i64::from(ay) * 751 + 16383) / 32767) as i32;
            assert_eq!((rx, ry), (sx, sy));
        }
        // Split-mode 600x752 viewports below the top tab bar map cleanly too.
        let split_r = (660, 40, 600, 752);
        assert_eq!(screen_to_viewport_abs(660, 40, split_r), Some((0, 0)));
        assert_eq!(
            screen_to_viewport_abs(1259, 791, split_r),
            Some((32767, 32767))
        );
        let (ax, ay) = screen_to_viewport_abs(960, 416, split_r).unwrap();
        let rx = 660 + ((i64::from(ax) * 599 + 16383) / 32767) as i32;
        let ry = 40 + ((i64::from(ay) * 751 + 16383) / 32767) as i32;
        assert_eq!((rx, ry), (960, 416));
    }

    #[test]
    fn pointer_packets() {
        let (e, n) = pointer_events(100, 200, PTR_PRESS).unwrap();
        let v: [(u16, u16, i32); 4] = e.map(|e| (e.ty, e.code, e.value));
        assert_eq!(n, 4);
        assert_eq!(v, [(3, 0, 100), (3, 1, 200), (1, 0x110, 1), (0, 0, 0)]);
        let (e, n) = pointer_events(-1, 99999, PTR_RELEASE).unwrap();
        assert_eq!((n, e[0].value, e[1].value, e[2].value), (4, 0, 32767, 0));
        assert_eq!(pointer_events(1, 2, PTR_MOVE).unwrap().1, 3);
        assert!(pointer_events(1, 2, 9).is_none());
    }

    fn keys(bytes: &[u8]) -> Vec<(u16, bool)> {
        let mut d = Set1Decoder::new();
        bytes
            .iter()
            .filter_map(|&b| d.feed(b))
            .map(|k| (k.code, k.down))
            .collect()
    }

    #[test]
    fn set1_make_break_and_extended() {
        assert_eq!(keys(&[0x1C, 0x9C]), [(KEY_ENTER, true), (KEY_ENTER, false)]);
        assert_eq!(keys(&[0x39, 0xB9]), [(KEY_SPACE, true), (KEY_SPACE, false)]);
        assert_eq!(keys(&[0x3B, 0xBB]), [(KEY_F1, true), (KEY_F1, false)]);
        assert_eq!(keys(&[0x01]), [(KEY_ESC, true)]);
        assert_eq!(keys(&[0x57, 0x58]), [(87, true), (88, true)]);
        assert_eq!(keys(&[0xE0, 0x48, 0xE0, 0xC8]), [(103, true), (103, false)]);
        assert_eq!(keys(&[0xE0, 0x1C]), [(96, true)]);
        assert_eq!(keys(&[0xE0, 0x38]), [(KEY_RIGHTALT, true)]);
        // The prefix applies to one byte only; unknown codes are dropped.
        assert_eq!(keys(&[0xE0, 0x48, 0x48]), [(103, true), (72, true)]);
        assert!(keys(&[0x00, 0x55, 0xE0, 0x7F]).is_empty());
        // Pause (E1 1D 45 E1 9D C5) yields nothing and does not desync the stream.
        assert_eq!(
            keys(&[0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5, 0x1C]),
            [(KEY_ENTER, true)]
        );
    }

    #[test]
    fn full_key_bitmap() {
        let k = config_reply(CFG_EV_BITS, EV_KEY as u8);
        let has = |c: u16| k.data[(c / 8) as usize] & (1 << (c % 8)) != 0;
        for c in 1..=127u16 {
            assert!(has(c), "KEY {c}");
        }
        assert!(has(BTN_LEFT) && has(BTN_RIGHT));
        assert!(!has(0) && !has(128) && !has(BTN_RIGHT + 1));
        assert_eq!(k.size, (BTN_RIGHT / 8 + 1) as u8);
    }

    #[test]
    fn every_decoded_key_is_advertised() {
        for ext in [false, true] {
            for make in 0..0x80u8 {
                let mut d = Set1Decoder::new();
                let bytes: &[u8] = if ext { &[0xE0, make] } else { &[make] };
                let mut out = None;
                for &b in bytes {
                    out = d.feed(b).or(out);
                }
                if let Some(e) = out {
                    assert!((KEY_FIRST..=KEY_LAST).contains(&e.code), "{ext} {make:#x}");
                }
            }
        }
    }

    #[test]
    fn set1_qwerty_and_modifiers() {
        // Make codes for the US-QWERTY rows map to the Linux KEY_* numbering.
        let k = |b: u8| keys(&[b])[0].0;
        assert_eq!(k(0x02), 2); // 1
        assert_eq!(k(0x0B), 11); // 0
        assert_eq!(k(0x10), 16); // Q
        assert_eq!(k(0x1E), 30); // A
        assert_eq!(k(0x23), 35); // H
        assert_eq!(k(0x2F), 47); // V
        assert_eq!(k(0x18), 24); // O
        assert_eq!(k(0x1F), 31); // S
        assert_eq!(k(0x2C), 44); // Z
        assert_eq!(k(0x2A), 42); // LEFTSHIFT
        assert_eq!(k(0x36), 54); // RIGHTSHIFT
        assert_eq!(k(0x1D), 29); // LEFTCTRL
        assert_eq!(k(0x0E), 14); // BACKSPACE
        assert_eq!(k(0x0F), 15); // TAB
        assert_eq!(k(0x29), 41); // GRAVE
        assert_eq!(k(0x35), 53); // SLASH
        // Shift+H (make, make, break, break) and the extended Left arrow / Delete / Home.
        assert_eq!(
            keys(&[0x2A, 0x23, 0xA3, 0xAA]),
            [(42, true), (35, true), (35, false), (42, false)]
        );
        assert_eq!(keys(&[0xE0, 0x4B, 0xE0, 0xCB]), [(105, true), (105, false)]);
        assert_eq!(keys(&[0xE0, 0x53]), [(111, true)]);
        assert_eq!(keys(&[0xE0, 0x47]), [(102, true)]);
        assert_eq!(keys(&[0xE0, 0x1D]), [(97, true)]);
        // Fake shift (E0 2A) from numlock/print-screen sequences is dropped.
        assert!(keys(&[0xE0, 0x2A, 0xE0, 0xAA]).is_empty());
    }

    fn act(h: &mut Hotkeys, code: u16, down: bool) -> KeyAction {
        h.on_key(KeyEvent { code, down })
    }

    #[test]
    fn ctrl_alt_q_exits_and_is_never_forwarded() {
        let mut h = Hotkeys::new();
        // Plain Q and Alt+Q / Ctrl+Q go to the guest.
        assert!(matches!(act(&mut h, KEY_Q, true), KeyAction::Forward(_)));
        assert!(matches!(act(&mut h, KEY_Q, false), KeyAction::Forward(_)));
        let _ = act(&mut h, KEY_LEFTCTRL, true);
        assert!(matches!(act(&mut h, KEY_Q, true), KeyAction::Forward(_)));
        assert!(matches!(act(&mut h, KEY_Q, false), KeyAction::Forward(_)));
        let _ = act(&mut h, KEY_RIGHTALT, true);
        assert_eq!(act(&mut h, KEY_Q, true), KeyAction::Exit);
        assert_eq!(act(&mut h, KEY_Q, false), KeyAction::Swallow);
        // Releasing the modifiers first still swallows the Q break.
        assert_eq!(act(&mut h, KEY_Q, true), KeyAction::Exit);
        let _ = act(&mut h, KEY_LEFTCTRL, false);
        assert_eq!(act(&mut h, KEY_Q, false), KeyAction::Swallow);
        // Ctrl is released now: Alt+Q alone is a normal key again.
        assert!(matches!(act(&mut h, KEY_Q, true), KeyAction::Forward(_)));
    }

    #[test]
    fn ctrl_shift_q_quits_desktop_and_swallows_release() {
        let mut h = Hotkeys::new();
        let _ = act(&mut h, KEY_LEFTCTRL, true);
        let _ = act(&mut h, 42, true); // KEY_LEFTSHIFT
        assert_eq!(act(&mut h, KEY_Q, true), KeyAction::QuitDesktop);
        assert_eq!(act(&mut h, KEY_Q, false), KeyAction::Swallow);
        let _ = act(&mut h, 42, false);
        let _ = act(&mut h, KEY_LEFTCTRL, false);
        // Plain Q after releasing modifiers is forwarded again.
        assert!(matches!(act(&mut h, KEY_Q, true), KeyAction::Forward(_)));
    }

    #[test]
    fn ctrl_shift_e_shuts_down_desktop_and_swallows_release() {
        let mut h = Hotkeys::new();
        let _ = act(&mut h, KEY_LEFTCTRL, true);
        let _ = act(&mut h, 42, true); // KEY_LEFTSHIFT
        assert_eq!(act(&mut h, KEY_E, true), KeyAction::ShutdownDesktop);
        assert_eq!(act(&mut h, KEY_E, false), KeyAction::Swallow);
        let _ = act(&mut h, 42, false);
        let _ = act(&mut h, KEY_LEFTCTRL, false);
        // Plain E after releasing modifiers is forwarded again.
        assert!(matches!(act(&mut h, KEY_E, true), KeyAction::Forward(_)));
    }

    #[test]
    fn ctrl_shift_d_opens_doom_tab_and_swallows_release() {
        let mut h = Hotkeys::new();
        let _ = act(&mut h, KEY_LEFTCTRL, true);
        let _ = act(&mut h, 42, true); // KEY_LEFTSHIFT
        assert_eq!(act(&mut h, 32, true), KeyAction::DoomTabNew); // KEY_D
        assert_eq!(act(&mut h, 32, false), KeyAction::Swallow);
        let _ = act(&mut h, 42, false);
        let _ = act(&mut h, KEY_LEFTCTRL, false);
        assert!(matches!(act(&mut h, 32, true), KeyAction::Forward(_)));
    }

    #[test]
    fn ctrl_n_opens_tab_launcher_and_swallows_release() {
        let mut h = Hotkeys::new();
        let _ = act(&mut h, KEY_LEFTCTRL, true);
        assert_eq!(act(&mut h, 49, true), KeyAction::TabLauncher); // KEY_N
        assert_eq!(act(&mut h, 49, false), KeyAction::Swallow);
        // Shift release is never swallowed.
        let _ = act(&mut h, 42, true);
        assert_eq!(
            act(&mut h, 42, false),
            KeyAction::Forward(KeyEvent {
                code: 42,
                down: false
            })
        );
    }

    #[test]
    fn hotkeys_are_consumed_with_their_release() {
        let mut h = Hotkeys::new();
        assert_eq!(act(&mut h, KEY_F1, true), KeyAction::Focus(0));
        assert_eq!(act(&mut h, KEY_F1, false), KeyAction::Swallow);
        assert_eq!(act(&mut h, KEY_F2, true), KeyAction::Focus(1));
        assert_eq!(act(&mut h, KEY_F2, false), KeyAction::Swallow);
        // Plain Tab goes to the guest, Alt+Tab does not.
        let tab = KeyEvent {
            code: KEY_TAB,
            down: true,
        };
        assert_eq!(h.on_key(tab), KeyAction::Forward(tab));
        assert_eq!(
            act(&mut h, KEY_TAB, false),
            KeyAction::Forward(KeyEvent {
                code: KEY_TAB,
                down: false
            })
        );
        assert!(matches!(
            act(&mut h, KEY_LEFTALT, true),
            KeyAction::Forward(_)
        ));
        assert_eq!(act(&mut h, KEY_TAB, true), KeyAction::Cycle);
        assert_eq!(act(&mut h, KEY_TAB, false), KeyAction::Swallow);
        assert!(matches!(
            act(&mut h, KEY_LEFTALT, false),
            KeyAction::Forward(_)
        ));
        assert_eq!(h.on_key(tab), KeyAction::Forward(tab));
        // Right Alt counts too and Alt state survives the other Alt's release.
        act(&mut h, KEY_RIGHTALT, true);
        act(&mut h, KEY_LEFTALT, true);
        act(&mut h, KEY_LEFTALT, false);
        assert_eq!(act(&mut h, KEY_TAB, true), KeyAction::Cycle);
    }

    #[test]
    fn mouse_packets_decode_and_resync() {
        let mut m = MouseDecoder::new();
        let mut run = |b: &[u8]| b.iter().filter_map(|&x| m.feed(x)).collect::<Vec<_>>();
        let p = run(&[0x09, 5, 7]);
        assert_eq!(p.len(), 1);
        assert_eq!(
            (p[0].dx, p[0].dy, p[0].left, p[0].right),
            (5, 7, true, false)
        );
        let p = run(&mouse_bytes(-3, -200, false));
        assert_eq!((p[0].dx, p[0].dy, p[0].left), (-3, -200, false));
        // A byte without bit 3 at a packet boundary is dropped; overflow packets are dropped.
        assert_eq!(run(&[0x00, 0x0A, 1, 2]).len(), 1);
        assert!(run(&[0x48, 1, 1]).is_empty());
        for dx in [-256, -1, 0, 1, 255] {
            for dy in [-256, -1, 0, 255] {
                let p = run(&mouse_bytes(dx, dy, true));
                assert_eq!((p[0].dx, p[0].dy, p[0].left), (dx, dy, true));
            }
        }
    }

    #[test]
    fn cursor_clamps_to_screen() {
        let mut c = Cursor::centered();
        assert_eq!((c.x, c.y), (640, 400));
        let p = |dx, dy| MousePacket {
            dx,
            dy,
            left: false,
            right: false,
            middle: false,
        };
        c.apply(&p(10, 10)); // up and right
        assert_eq!((c.x, c.y), (650, 390));
        for _ in 0..20 {
            c.apply(&p(255, -255));
        }
        assert_eq!((c.x, c.y), (1279, 799));
        for _ in 0..20 {
            c.apply(&p(-255, 255));
        }
        assert_eq!((c.x, c.y), (0, 0));
    }

    #[test]
    fn key_packet() {
        let e = key_events(KEY_F1, true);
        assert_eq!((e[0].ty, e[0].code, e[0].value, e[1].ty), (1, 59, 1, 0));
        assert_eq!(key_events(KEY_ENTER, false)[0].value, 0);
    }

    #[test]
    fn config_bytes_follow_selectors() {
        assert_eq!(config_byte(CFG_ID_NAME, 0, 0), CFG_ID_NAME);
        assert_eq!(config_byte(CFG_ID_NAME, 0, 2) as usize, NAME.len());
        assert_eq!(config_byte(CFG_ID_NAME, 0, 8), NAME[0]);
        assert_eq!(config_byte(CFG_ID_NAME, 0, 0x200), 0);
    }

    #[test]
    fn tab_select_and_toggle_view_mode_hotkeys() {
        let mut h = Hotkeys::new();
        let act = |h: &mut Hotkeys, code, down| h.on_key(KeyEvent { code, down });
        // Plain 1..4 forward normally.
        for code in [KEY_1, KEY_2, KEY_3, KEY_4] {
            let ev = KeyEvent { code, down: true };
            assert_eq!(h.on_key(ev), KeyAction::Forward(ev));
            let up = KeyEvent { code, down: false };
            assert_eq!(h.on_key(up), KeyAction::Forward(up));
        }
        // Hold Left Ctrl: Ctrl+1..4 produce TabSelect(1..=4) and swallow releases.
        assert!(matches!(
            act(&mut h, KEY_LEFTCTRL, true),
            KeyAction::Forward(_)
        ));
        for (i, code) in [KEY_1, KEY_2, KEY_3, KEY_4].into_iter().enumerate() {
            assert_eq!(act(&mut h, code, true), KeyAction::TabSelect((i + 1) as u8));
            assert_eq!(act(&mut h, code, false), KeyAction::Swallow);
        }
        // Ctrl+Tab produces ToggleViewMode and swallows release.
        assert_eq!(act(&mut h, KEY_TAB, true), KeyAction::ToggleViewMode);
        assert_eq!(act(&mut h, KEY_TAB, false), KeyAction::Swallow);
        // Release Ctrl: plain Tab forwards again.
        assert!(matches!(
            act(&mut h, KEY_LEFTCTRL, false),
            KeyAction::Forward(_)
        ));
        let tab = KeyEvent {
            code: KEY_TAB,
            down: true,
        };
        assert_eq!(h.on_key(tab), KeyAction::Forward(tab));
        // Alt+Tab still produces Cycle.
        act(&mut h, KEY_LEFTALT, true);
        assert_eq!(act(&mut h, KEY_TAB, true), KeyAction::Cycle);
        assert_eq!(act(&mut h, KEY_TAB, false), KeyAction::Swallow);
        act(&mut h, KEY_LEFTALT, false);
        // Right Ctrl also works.
        act(&mut h, KEY_RIGHTCTRL, true);
        assert_eq!(act(&mut h, KEY_3, true), KeyAction::TabSelect(3));
        assert_eq!(act(&mut h, KEY_3, false), KeyAction::Swallow);
        assert_eq!(act(&mut h, KEY_TAB, true), KeyAction::ToggleViewMode);
        assert_eq!(act(&mut h, KEY_TAB, false), KeyAction::Swallow);
    }

    #[test]
    fn tab_new_and_close_hotkeys() {
        let mut h = Hotkeys::new();
        let act = |h: &mut Hotkeys, code, down| h.on_key(KeyEvent { code, down });
        // Plain T and W forward normally.
        for code in [KEY_T, KEY_W] {
            let ev = KeyEvent { code, down: true };
            assert_eq!(h.on_key(ev), KeyAction::Forward(ev));
            let up = KeyEvent { code, down: false };
            assert_eq!(h.on_key(up), KeyAction::Forward(up));
        }
        // Ctrl+T -> TabNew, Ctrl+W -> TabClose (releases swallowed).
        act(&mut h, KEY_LEFTCTRL, true);
        assert_eq!(act(&mut h, KEY_T, true), KeyAction::TabNew);
        assert_eq!(act(&mut h, KEY_T, false), KeyAction::Swallow);
        assert_eq!(act(&mut h, KEY_W, true), KeyAction::TabClose);
        assert_eq!(act(&mut h, KEY_W, false), KeyAction::Swallow);
        // Ctrl+Shift+T triggers DispTabNew (distinct from Ctrl+T -> TabNew) and swallows release.
        act(&mut h, 42, true); // KEY_LEFTSHIFT
        assert_eq!(act(&mut h, KEY_T, true), KeyAction::DispTabNew);
        assert_eq!(act(&mut h, KEY_T, false), KeyAction::Swallow);
        act(&mut h, 42, false);
        act(&mut h, KEY_LEFTCTRL, false);
        // Right Ctrl + Right Shift + T also triggers DispTabNew.
        act(&mut h, KEY_RIGHTCTRL, true);
        assert_eq!(act(&mut h, KEY_T, true), KeyAction::TabNew);
        assert_eq!(act(&mut h, KEY_T, false), KeyAction::Swallow);
        act(&mut h, 54, true); // KEY_RIGHTSHIFT
        assert_eq!(act(&mut h, KEY_T, true), KeyAction::DispTabNew);
        assert_eq!(act(&mut h, KEY_T, false), KeyAction::Swallow);
        act(&mut h, 54, false);
        assert_eq!(act(&mut h, KEY_W, true), KeyAction::TabClose);
        assert_eq!(act(&mut h, KEY_W, false), KeyAction::Swallow);
    }

    #[test]
    fn topbar_compartment_control_hotkeys() {
        let mut h = Hotkeys::new();
        let act = |h: &mut Hotkeys, code, down| h.on_key(KeyEvent { code, down });
        // Ctrl+N stays TabLauncher when Shift is not held.
        act(&mut h, KEY_LEFTCTRL, true);
        assert_eq!(act(&mut h, 49, true), KeyAction::TabLauncher);
        assert_eq!(act(&mut h, 49, false), KeyAction::Swallow);
        // Ctrl+Shift+N/P/B/U/M trigger top-bar compartment controls and swallow releases.
        act(&mut h, 42, true); // KEY_LEFTSHIFT
        assert_eq!(act(&mut h, 49, true), KeyAction::VpnToggle);
        assert_eq!(act(&mut h, 49, false), KeyAction::Swallow);
        assert_eq!(act(&mut h, 25, true), KeyAction::VpnToggle); // KEY_P (scancode 0x19)
        assert_eq!(act(&mut h, 25, false), KeyAction::Swallow);
        assert_eq!(act(&mut h, 48, true), KeyAction::DebTabNew);
        assert_eq!(act(&mut h, 48, false), KeyAction::Swallow);
        assert_eq!(act(&mut h, 22, true), KeyAction::UsbToggle);
        assert_eq!(act(&mut h, 22, false), KeyAction::Swallow);
        assert_eq!(act(&mut h, 50, true), KeyAction::AudioMuteToggle);
        assert_eq!(act(&mut h, 50, false), KeyAction::Swallow);
        act(&mut h, 42, false);
        act(&mut h, KEY_LEFTCTRL, false);
    }
}
