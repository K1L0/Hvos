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
pub const EV_LED: u16 = 0x11;
pub const SYN_REPORT: u16 = 0;
pub const KEY_ESC: u16 = 1;
pub const KEY_ENTER: u16 = 28;
pub const KEY_SPACE: u16 = 57;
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
            EV_SYN => return bitmap(&[EV_SYN, EV_KEY, EV_LED]),
            EV_KEY => return bitmap(&[KEY_ESC, KEY_ENTER, KEY_SPACE]),
            EV_LED => return bitmap(&[LED_CAPSL]),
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
        assert_eq!(k.size, 8); // highest key 57 -> byte 7
        assert_ne!(k.data[(KEY_ENTER / 8) as usize] & (1 << (KEY_ENTER % 8)), 0);
        let t = config_reply(CFG_EV_BITS, 0);
        assert_eq!(t.data[0] & 0b11, 0b11);
        assert_eq!(config_reply(CFG_EV_BITS, 2).size, 0); // no EV_REL
        assert_eq!(config_reply(CFG_UNSET, 0).size, 0);
    }

    #[test]
    fn config_bytes_follow_selectors() {
        assert_eq!(config_byte(CFG_ID_NAME, 0, 0), CFG_ID_NAME);
        assert_eq!(config_byte(CFG_ID_NAME, 0, 2) as usize, NAME.len());
        assert_eq!(config_byte(CFG_ID_NAME, 0, 8), NAME[0]);
        assert_eq!(config_byte(CFG_ID_NAME, 0, 0x200), 0);
    }
}
