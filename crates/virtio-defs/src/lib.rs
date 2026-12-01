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
}
