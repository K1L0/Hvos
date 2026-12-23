#![no_std]

//! VirtIO 1.0+ ("modern") PCI transport pieces that do not need hypervisor state:
//! the capability bytes advertised in PCI config space, the BAR4 register layout, the common
//! configuration register file, an x86 MMIO instruction decoder and the virtio-gpu control
//! replies. The hypervisor wires these to a BAR that is never mapped, so every guest access
//! is an `#NPF` that gets decoded and emulated.

extern crate alloc;

pub mod ahci;
pub mod audio;
pub mod blk;
pub mod crypt_blk;
pub mod firewall;
pub mod gpu;
pub mod gpu2d;
pub mod hda;
pub mod hid_kbd;
pub mod hid_mouse;
pub mod input;
pub mod mmio;
pub mod net;
pub mod net_gw;
pub mod qrexec;
pub mod r8125;
pub mod topbar;
pub mod usb;
pub mod vm_conf;
pub mod vpn;
pub mod vring;
pub mod wg;

/// Feature bit 32: the device follows the VirtIO 1.0 specification.
pub const VIRTIO_F_VERSION_1: u64 = 1 << 32;

/// Device status bits.
pub const STATUS_FEATURES_OK: u8 = 8;

/// Size of the BAR and offsets of the four capability regions inside it.
pub const BAR_SIZE: u64 = 0x4000;
pub const COMMON_OFF: u32 = 0x0000;
pub const COMMON_LEN: u32 = 0x1000;
pub const ISR_OFF: u32 = 0x1000;
pub const ISR_LEN: u32 = 0x1000;
pub const DEVICE_OFF: u32 = 0x2000;
pub const DEVICE_LEN: u32 = 0x1000;
pub const NOTIFY_OFF: u32 = 0x3000;
pub const NOTIFY_LEN: u32 = 0x1000;
/// Byte distance between the notify addresses of consecutive queues.
pub const NOTIFY_MULT: u32 = 4;

/// Largest ring the device accepts (`queue_size` is writable up to this value).
pub const QUEUE_MAX: u16 = 64;
/// Value reported for the MSI-X vector registers (MSI-X is not offered).
pub const NO_VECTOR: u16 = 0xFFFF;

/// PCI vendor-specific capability types.
pub const CAP_COMMON_CFG: u8 = 1;
pub const CAP_NOTIFY_CFG: u8 = 2;
pub const CAP_ISR_CFG: u8 = 3;
pub const CAP_DEVICE_CFG: u8 = 4;

/// Config space offset of the first capability and byte length of the whole capability area.
pub const CAP_START: usize = 0x40;
pub const CAP_AREA_LEN: usize = 0x44;

const fn put_cap(
    b: &mut [u8; CAP_AREA_LEN],
    at: usize,
    next: u8,
    len: u8,
    cfg_type: u8,
    off: u32,
    size: u32,
) {
    b[at] = 0x09; // PCI_CAP_ID_VNDR
    b[at + 1] = next;
    b[at + 2] = len;
    b[at + 3] = cfg_type;
    b[at + 4] = 4; // BAR4
    let o = off.to_le_bytes();
    let s = size.to_le_bytes();
    let mut i = 0;
    while i < 4 {
        b[at + 8 + i] = o[i];
        b[at + 12 + i] = s[i];
        i += 1;
    }
}

const fn build_caps() -> [u8; CAP_AREA_LEN] {
    let mut b = [0u8; CAP_AREA_LEN];
    put_cap(
        &mut b,
        0x00,
        0x50,
        16,
        CAP_COMMON_CFG,
        COMMON_OFF,
        COMMON_LEN,
    );
    put_cap(
        &mut b,
        0x10,
        0x64,
        20,
        CAP_NOTIFY_CFG,
        NOTIFY_OFF,
        NOTIFY_LEN,
    );
    let m = NOTIFY_MULT.to_le_bytes();
    b[0x10 + 16] = m[0];
    b[0x10 + 17] = m[1];
    b[0x10 + 18] = m[2];
    b[0x10 + 19] = m[3];
    put_cap(&mut b, 0x24, 0x74, 16, CAP_ISR_CFG, ISR_OFF, ISR_LEN);
    put_cap(
        &mut b,
        0x34,
        0x00,
        16,
        CAP_DEVICE_CFG,
        DEVICE_OFF,
        DEVICE_LEN,
    );
    b
}

/// PCI config space bytes `0x40..0x84`: the capability list (common, notify, ISR, device).
pub const CAP_AREA: [u8; CAP_AREA_LEN] = build_caps();

/// Config space dword at byte offset `reg` (4-aligned) inside the capability area, else 0.
pub fn cap_dword(reg: u8) -> u32 {
    let r = reg as usize;
    if r < CAP_START || r + 4 > CAP_START + CAP_AREA_LEN {
        return 0;
    }
    let o = r - CAP_START;
    u32::from_le_bytes([
        CAP_AREA[o],
        CAP_AREA[o + 1],
        CAP_AREA[o + 2],
        CAP_AREA[o + 3],
    ])
}

/// Side effect of a write to the common configuration structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    None,
    /// `device_status` was set to 0: reset the device.
    Reset,
    /// The driver wrote 1 to `queue_enable` of this queue.
    QueueEnable(u16),
}

/// Ring configuration of one queue as programmed through the common configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueCfg {
    pub size: u16,
    pub enable: bool,
    pub desc: u64,
    pub avail: u64,
    pub used: u64,
}

/// `struct virtio_pci_common_cfg` register file for a device with `NQ` queues.
#[derive(Debug, Clone)]
pub struct CommonCfg<const NQ: usize> {
    device_features: u64,
    feature_sel: u32,
    driver_feature_sel: u32,
    driver_features: u64,
    status: u8,
    generation: u8,
    queue_sel: u16,
    pub queues: [QueueCfg; NQ],
}

/// (start, width) of each field of the common configuration structure.
const FIELDS: [(u32, u32); 19] = [
    (0x00, 4), // device_feature_select
    (0x04, 4), // device_feature
    (0x08, 4), // driver_feature_select
    (0x0C, 4), // driver_feature
    (0x10, 2), // msix_config
    (0x12, 2), // num_queues
    (0x14, 1), // device_status
    (0x15, 1), // config_generation
    (0x16, 2), // queue_select
    (0x18, 2), // queue_size
    (0x1A, 2), // queue_msix_vector
    (0x1C, 2), // queue_enable
    (0x1E, 2), // queue_notify_off
    (0x20, 4), // queue_desc lo
    (0x24, 4), // queue_desc hi
    (0x28, 4), // queue_driver lo
    (0x2C, 4), // queue_driver hi
    (0x30, 4), // queue_device lo
    (0x34, 4), // queue_device hi
];

fn field_at(off: u32) -> Option<(u32, u32)> {
    FIELDS
        .iter()
        .copied()
        .find(|&(s, w)| off >= s && off < s + w)
}

impl<const NQ: usize> CommonCfg<NQ> {
    pub const fn new(device_features: u64) -> Self {
        Self {
            device_features,
            feature_sel: 0,
            driver_feature_sel: 0,
            driver_features: 0,
            status: 0,
            generation: 0,
            queue_sel: 0,
            queues: [QueueCfg {
                size: QUEUE_MAX,
                enable: false,
                desc: 0,
                avail: 0,
                used: 0,
            }; NQ],
        }
    }

    /// Back to the power-on state (the device's features stay).
    pub fn reset(&mut self) {
        *self = Self::new(self.device_features);
    }

    pub fn status(&self) -> u8 {
        self.status
    }

    pub fn driver_features(&self) -> u64 {
        self.driver_features
    }

    /// Selected queue, if the selector names a real queue.
    fn sel(&self) -> Option<usize> {
        let q = self.queue_sel as usize;
        (q < NQ).then_some(q)
    }

    /// Mark `q` disabled again (the hypervisor rejected its ring addresses).
    pub fn clear_enable(&mut self, q: u16) {
        if let Some(c) = self.queues.get_mut(q as usize) {
            c.enable = false;
        }
    }

    fn read_field(&self, start: u32) -> u32 {
        let q = self.sel().map(|i| self.queues[i]);
        let half = |v: u64, hi: bool| if hi { (v >> 32) as u32 } else { v as u32 };
        match start {
            0x00 => self.feature_sel,
            0x04 => match self.feature_sel {
                0 => self.device_features as u32,
                1 => (self.device_features >> 32) as u32,
                _ => 0,
            },
            0x08 => self.driver_feature_sel,
            0x0C => match self.driver_feature_sel {
                0 => self.driver_features as u32,
                1 => (self.driver_features >> 32) as u32,
                _ => 0,
            },
            0x10 | 0x1A => NO_VECTOR as u32,
            0x12 => NQ as u32,
            0x14 => self.status as u32,
            0x15 => self.generation as u32,
            0x16 => self.queue_sel as u32,
            0x18 => q.map_or(0, |c| c.size as u32),
            0x1C => q.map_or(0, |c| c.enable as u32),
            0x1E => self.sel().map_or(0, |i| i as u32),
            0x20 => q.map_or(0, |c| half(c.desc, false)),
            0x24 => q.map_or(0, |c| half(c.desc, true)),
            0x28 => q.map_or(0, |c| half(c.avail, false)),
            0x2C => q.map_or(0, |c| half(c.avail, true)),
            0x30 => q.map_or(0, |c| half(c.used, false)),
            0x34 => q.map_or(0, |c| half(c.used, true)),
            _ => 0,
        }
    }

    /// Read `size` (1, 2 or 4) bytes at `off` of the structure; unknown bytes read 0.
    pub fn read(&self, off: u32, size: u8) -> u32 {
        let mut out = 0u32;
        for i in 0..size as u32 {
            let b = match field_at(off + i) {
                Some((s, _)) => (self.read_field(s) >> (8 * (off + i - s))) as u8,
                None => 0,
            };
            out |= (b as u32) << (8 * i);
        }
        out
    }

    /// Write `size` bytes at `off`. Accesses that are not contained in one field are ignored.
    pub fn write(&mut self, off: u32, size: u8, val: u32) -> Event {
        let Some((start, width)) = field_at(off) else {
            return Event::None;
        };
        if off + size as u32 > start + width {
            return Event::None;
        }
        // Merge a partial write into the field's current value.
        let shift = 8 * (off - start);
        let mask = if size >= 4 {
            u32::MAX
        } else {
            ((1u32 << (8 * size as u32)) - 1) << shift
        };
        let v = (self.read_field(start) & !mask) | ((val << shift) & mask);
        let sel = self.sel();
        match start {
            0x00 => self.feature_sel = v,
            0x08 => self.driver_feature_sel = v,
            0x0C => match self.driver_feature_sel {
                0 => self.driver_features = (self.driver_features & !0xFFFF_FFFF) | v as u64,
                1 => self.driver_features = (self.driver_features & 0xFFFF_FFFF) | (v as u64) << 32,
                _ => {}
            },
            0x14 => {
                let mut st = v as u8;
                if st == 0 {
                    self.reset();
                    return Event::Reset;
                }
                // FEATURES_OK sticks only for a subset of the offered features that includes 1.0.
                if st & STATUS_FEATURES_OK != 0
                    && (self.driver_features & !self.device_features != 0
                        || self.driver_features & VIRTIO_F_VERSION_1 == 0)
                {
                    st &= !STATUS_FEATURES_OK;
                }
                self.status = st;
            }
            0x16 => self.queue_sel = v as u16,
            0x18 => {
                if let Some(i) = sel {
                    let n = v as u16;
                    if n != 0 && n <= QUEUE_MAX && n.is_power_of_two() && !self.queues[i].enable {
                        self.queues[i].size = n;
                    }
                }
            }
            0x1C => {
                if let Some(i) = sel {
                    if v & 1 != 0 && !self.queues[i].enable {
                        self.queues[i].enable = true;
                        return Event::QueueEnable(i as u16);
                    }
                }
            }
            0x20..=0x34 => {
                if let Some(i) = sel {
                    if !self.queues[i].enable {
                        let slot = match start {
                            0x20 | 0x24 => &mut self.queues[i].desc,
                            0x28 | 0x2C => &mut self.queues[i].avail,
                            _ => &mut self.queues[i].used,
                        };
                        let hi = (start & 4) != 0;
                        if hi {
                            *slot = (*slot & 0xFFFF_FFFF) | (v as u64) << 32;
                        } else {
                            *slot = (*slot & !0xFFFF_FFFF) | v as u64;
                        }
                    }
                }
            }
            _ => {}
        }
        Event::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_form_a_valid_list() {
        // Walk the list from 0x34's pointer (0x40).
        let mut at = CAP_START;
        let mut types = [0u8; 4];
        let mut n = 0;
        while at != 0 {
            let o = at - CAP_START;
            assert_eq!(CAP_AREA[o], 0x09);
            let len = CAP_AREA[o + 2] as usize;
            types[n] = CAP_AREA[o + 3];
            assert_eq!(CAP_AREA[o + 4], 4, "BAR4");
            let off = cap_dword((at + 8) as u8);
            let size = cap_dword((at + 12) as u8);
            assert!(off as u64 + size as u64 <= BAR_SIZE);
            if types[n] == CAP_NOTIFY_CFG {
                assert_eq!(len, 20);
                assert_eq!(cap_dword((at + 16) as u8), NOTIFY_MULT);
            } else {
                assert_eq!(len, 16);
            }
            n += 1;
            at = CAP_AREA[o + 1] as usize;
        }
        assert_eq!(types, [1, 2, 3, 4]);
        assert_eq!(cap_dword(0x40), 0x0110_5009); // vndr 9, next 0x50, len 16, type 1
    }

    #[test]
    fn features_and_status() {
        let mut c = CommonCfg::<2>::new(VIRTIO_F_VERSION_1);
        assert_eq!(c.read(0x12, 2), 2);
        c.write(0x00, 4, 0);
        assert_eq!(c.read(0x04, 4), 0);
        c.write(0x00, 4, 1);
        assert_eq!(c.read(0x04, 4), 1);
        c.write(0x14, 1, 1 | 2);
        // Driver forgets VERSION_1: FEATURES_OK is refused.
        c.write(0x14, 1, 1 | 2 | 8);
        assert_eq!(c.status() & 8, 0);
        c.write(0x08, 4, 1);
        c.write(0x0C, 4, 1);
        c.write(0x14, 1, 1 | 2 | 8);
        assert_eq!(c.status(), 11);
        // Driver asks for a feature we do not have.
        c.write(0x08, 4, 0);
        c.write(0x0C, 4, 1);
        c.write(0x14, 1, 1 | 2 | 8);
        assert_eq!(c.status() & 8, 0);
        assert_eq!(c.write(0x14, 1, 0), Event::Reset);
        assert_eq!(c.driver_features(), 0);
        assert_eq!(c.status(), 0);
    }

    #[test]
    fn queue_programming() {
        let mut c = CommonCfg::<2>::new(VIRTIO_F_VERSION_1);
        c.write(0x16, 2, 1);
        assert_eq!(c.read(0x18, 2), 64);
        assert_eq!(c.read(0x1E, 2), 1);
        c.write(0x18, 2, 32);
        assert_eq!(c.read(0x18, 2), 32);
        c.write(0x18, 2, 33); // not a power of two
        c.write(0x18, 2, 128); // too big
        assert_eq!(c.read(0x18, 2), 32);
        c.write(0x20, 4, 0x1000);
        c.write(0x24, 4, 0x1);
        c.write(0x28, 4, 0x2000);
        c.write(0x30, 4, 0x3000);
        assert_eq!(c.queues[1].desc, 0x1_0000_1000);
        assert_eq!(c.read(0x24, 4), 1);
        assert_eq!(c.write(0x1C, 2, 1), Event::QueueEnable(1));
        assert_eq!(c.read(0x1C, 2), 1);
        // Queue 0 is untouched, queue 2 does not exist.
        c.write(0x16, 2, 0);
        assert_eq!(c.read(0x1C, 2), 0);
        c.write(0x16, 2, 2);
        assert_eq!(c.read(0x18, 2), 0);
        assert_eq!(c.write(0x1C, 2, 1), Event::None);
        // Byte-wise status and 8-bit reads work.
        assert_eq!(c.read(0x12, 1), 2);
        assert_eq!(c.read(0x13, 1), 0);
    }
}
