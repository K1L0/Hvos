#![no_std]

//! PCI Configuration Space & Split Virtqueue ABI definitions for hvos.

pub const PCI_CONFIG_ADDR: u16 = 0x0CF8;
pub const PCI_CONFIG_DATA: u16 = 0x0CFC;

pub const VIRTIO_VENDOR_ID: u16 = 0x1AF4;
pub const VIRTIO_DEV_BLK: u16 = 0x1001;
pub const VIRTIO_DEV_CONSOLE: u16 = 0x1003;

pub const VIRTIO_STATUS_ACKNOWLEDGE: u8 = 1;
pub const VIRTIO_STATUS_DRIVER: u8 = 2;
pub const VIRTIO_STATUS_DRIVER_OK: u8 = 4;
pub const VIRTIO_STATUS_FAILED: u8 = 128;

pub const VIRTIO_REG_DEVICE_FEATURES: u16 = 0x00;
pub const VIRTIO_REG_GUEST_FEATURES: u16 = 0x04;
pub const VIRTIO_REG_QUEUE_PFN: u16 = 0x08;
pub const VIRTIO_REG_QUEUE_SIZE: u16 = 0x0C;
pub const VIRTIO_REG_QUEUE_SELECT: u16 = 0x0E;
pub const VIRTIO_REG_QUEUE_NOTIFY: u16 = 0x10;
pub const VIRTIO_REG_DEVICE_STATUS: u16 = 0x12;
pub const VIRTIO_REG_ISR_STATUS: u16 = 0x13;
pub const VIRTIO_REG_DEV_CFG: u16 = 0x14;

pub const VIRTQ_DESC_F_NEXT: u16 = 1;
pub const VIRTQ_DESC_F_WRITE: u16 = 2;

pub const VIRTIO_BLK_T_IN: u32 = 0;
pub const VIRTIO_BLK_T_OUT: u32 = 1;
pub const VIRTIO_BLK_S_OK: u8 = 0;
pub const VIRTIO_BLK_S_IOERR: u8 = 1;
pub const VIRTIO_BLK_S_UNSUPP: u8 = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtqDesc {
    pub addr: u64,
    pub len: u32,
    pub flags: u16,
    pub next: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtqUsedElem {
    pub id: u32,
    pub len: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtioBlkReqHdr {
    pub req_type: u32,
    pub reserved: u32,
    pub sector: u64,
}

pub const fn used_ring_offset(queue_size: u16) -> usize {
    let desc_bytes = (queue_size as usize) * core::mem::size_of::<VirtqDesc>();
    let avail_bytes = 4 + (queue_size as usize) * 2;
    let total = desc_bytes + avail_bytes;
    (total + 4095) & !4095
}

/// Decode a PCI Mechanism #1 CONFIG_ADDRESS value (port 0xCF8).
/// Returns `Some((bus, dev, func, reg_offset))` when the enable bit (31) is set.
/// `reg_offset` is the register byte offset with the low 2 bits cleared.
pub const fn decode_pci_addr(addr: u32) -> Option<(u8, u8, u8, u8)> {
    if addr & 0x8000_0000 == 0 {
        return None;
    }
    let bus = ((addr >> 16) & 0xFF) as u8;
    let dev = ((addr >> 11) & 0x1F) as u8;
    let func = ((addr >> 8) & 0x7) as u8;
    let reg = (addr & 0xFC) as u8;
    Some((bus, dev, func, reg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

    #[test]
    fn abi_struct_sizes() {
        assert_eq!(size_of::<VirtqDesc>(), 16);
        assert_eq!(size_of::<VirtqUsedElem>(), 8);
        assert_eq!(size_of::<VirtioBlkReqHdr>(), 16);
        assert_eq!(used_ring_offset(64), 4096);
    }

    #[test]
    fn pci_addr_decode() {
        assert_eq!(decode_pci_addr(0x0000_0000), None);
        assert_eq!(decode_pci_addr(0x7FFF_FFFF), None);
        assert_eq!(decode_pci_addr(0x8000_0000), Some((0, 0, 0, 0)));
        assert_eq!(decode_pci_addr(0x8000_0800), Some((0, 1, 0, 0)));
        assert_eq!(decode_pci_addr(0x8001_1204), Some((1, 2, 2, 4)));
        assert_eq!(decode_pci_addr(0x80FF_FFFF), Some((0xFF, 0x1F, 7, 0xFC)));
        // Low two bits of the register offset are masked.
        assert_eq!(decode_pci_addr(0x8000_0803), Some((0, 1, 0, 0)));
    }

    #[test]
    fn desc_flags_and_status() {
        assert_eq!(VIRTQ_DESC_F_NEXT, 1);
        assert_eq!(VIRTQ_DESC_F_WRITE, 2);
        assert_eq!(VIRTQ_DESC_F_NEXT & VIRTQ_DESC_F_WRITE, 0);
        let d = VirtqDesc {
            flags: VIRTQ_DESC_F_NEXT | VIRTQ_DESC_F_WRITE,
            ..Default::default()
        };
        assert_ne!(d.flags & VIRTQ_DESC_F_NEXT, 0);
        assert_ne!(d.flags & VIRTQ_DESC_F_WRITE, 0);
    }

    #[test]
    fn used_ring_offset_values() {
        // 16*q desc + (4 + 2*q) avail, rounded up to 4096.
        assert_eq!(used_ring_offset(1), 4096);
        assert_eq!(used_ring_offset(128), 4096);
        // 16*200 + 404 = 3604 -> 4096; 16*256 + 516 = 4612 -> 8192.
        assert_eq!(used_ring_offset(200), 4096);
        assert_eq!(used_ring_offset(256), 8192);
        assert_eq!(used_ring_offset(0), 4096);
    }
}
