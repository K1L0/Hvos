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
pub const EV_ABS: u16 = 0x03;
pub const EV_LED: u16 = 0x11;
pub const SYN_REPORT: u16 = 0;
pub const KEY_ESC: u16 = 1;
pub const KEY_ENTER: u16 = 28;
pub const KEY_SPACE: u16 = 57;
pub const BTN_LEFT: u16 = 0x110;
pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
/// Range of the absolute pointer axes: `0..=ABS_MAX` spans the whole domain viewport.
pub const ABS_MIN: i32 = 0;
pub const ABS_MAX: i32 = 32767;
pub const LED_CAPSL: u16 = 1;
pub const BUS_VIRTUAL: u16 = 0x06;

/// Device name reported through `CFG_ID_NAME`.
pub const NAME: &[u8] = b"hvos virtio keyboard";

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
            (d * i64::from(ABS_MAX) / (i64::from(len) - 1)) as i32
        }
    };
    Some((norm(dx, w), norm(dy, h)))
}

/// Compositor focus rule: with no focused domain (`focused == u32::MAX`) input is ungated;
/// otherwise only the focused domain may receive events.
pub const fn focus_allows(focused: u32, dom: u32) -> bool {
    focused == u32::MAX || focused == dom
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
            EV_KEY => return bitmap(&[KEY_ESC, KEY_ENTER, KEY_SPACE, BTN_LEFT]),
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn config_bytes_follow_selectors() {
        assert_eq!(config_byte(CFG_ID_NAME, 0, 0), CFG_ID_NAME);
        assert_eq!(config_byte(CFG_ID_NAME, 0, 2) as usize, NAME.len());
        assert_eq!(config_byte(CFG_ID_NAME, 0, 8), NAME[0]);
        assert_eq!(config_byte(CFG_ID_NAME, 0, 0x200), 0);
    }
}
