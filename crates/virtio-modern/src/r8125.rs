//! Pure `#![no_std]` Realtek RTL8125 (`10ec:8125`, 2.5GbE) register definitions, DMA descriptor
//! encoding/decoding, PCI BAR selection, and PHY link/speed decoding.
//!
//! Kept hardware-I/O free so every bitfield, descriptor transition, FCS trim, and short-frame
//! padding edge case is unit-tested on the host (`cargo test -p virtio-modern`).

/// Maximum Ethernet frame length without FCS (matches `hv_abi::NET_FRAME_MAX`).
pub const NET_FRAME_MAX: usize = 1518;

/// Realtek PCI Vendor ID.
pub const REALTEK_VENDOR: u16 = 0x10EC;
/// Realtek RTL8125 / RTL8125B / RTL8125BG / RTL8125BP 2.5GbE PCI Device ID.
pub const RTL8125_DEVICE: u16 = 0x8125;

/// PCI class/subclass/prog-if code for standard Ethernet controllers (`0x020000`).
pub const PCI_CLASS_ETHERNET: u32 = 0x02_00_00;

// RTL8125 MMIO register offsets (BAR2, 64 KiB window).
pub const REG_IDR0: usize = 0x00;
pub const REG_IDR4: usize = 0x04;
pub const REG_MAR0: usize = 0x08;
pub const REG_MAR4: usize = 0x0C;
pub const REG_TNPDS_LO: usize = 0x20;
pub const REG_TNPDS_HI: usize = 0x24;
pub const REG_THPDS_LO: usize = 0x28;
pub const REG_THPDS_HI: usize = 0x2C;
pub const REG_CHIP_CMD: usize = 0x37;
pub const REG_IMR0_8125: usize = 0x38;
pub const REG_ISR0_8125: usize = 0x3C;
pub const REG_TX_CONFIG: usize = 0x40;
pub const REG_RX_CONFIG: usize = 0x44;
pub const REG_CFG9346: usize = 0x50;
pub const REG_PHY_STATUS: usize = 0x6C;
pub const REG_TPPOLL_8125: usize = 0x90;
pub const REG_RX_MAX_SIZE: usize = 0xDA;
pub const REG_CPLUS_CMD: usize = 0xE0;
pub const REG_RDSAR_LO: usize = 0xE4;
pub const REG_RDSAR_HI: usize = 0xE8;
pub const REG_MTPS: usize = 0xEC;
pub const REG_MISC: usize = 0xF0;
pub const REG_RSS_CTRL_8125: usize = 0x4500;

// ChipCmd (`0x37`) bits.
pub const CMD_TX_ENB: u8 = 1 << 2;
pub const CMD_RX_ENB: u8 = 1 << 3;
pub const CMD_RESET: u8 = 1 << 4;

// TxPoll_8125 (`0x90`) bits.
pub const TPPOLL_NPQ: u8 = 1 << 0;

// Cfg9346 (`0x50`) values.
pub const CFG9346_LOCK: u8 = 0x00;
pub const CFG9346_UNLOCK: u8 = 0xC0;

// TxConfig (`0x40`) bits.
pub const TXCFG_AUTO_FIFO: u32 = 1 << 7;
pub const TXCFG_MAX_DMA_UNLIMITED: u32 = 7 << 8;
pub const TXCFG_EMPTY: u32 = 1 << 11;
pub const TXCFG_IFG_STD: u32 = 3 << 24;
pub const TXCFG_HWREV_MASK: u32 = 0x7CF0_0000;

// RxConfig (`0x44`) bits.
pub const RXCFG_APM: u32 = 1 << 1;
pub const RXCFG_AM: u32 = 1 << 2;
pub const RXCFG_AB: u32 = 1 << 3;
pub const RXCFG_MAX_DMA_UNLIMITED: u32 = 7 << 8;
pub const RXCFG_EARLY_OFF_V2: u32 = 1 << 11;
pub const RXCFG_FIFO_NONE: u32 = 7 << 13;
pub const RXCFG_FETCH_DFLT_8125: u32 = 8 << 27;

// MISC (`0xF0`) bits.
pub const MISC_RXDV_GATED_EN: u32 = 1 << 19;

// MTPS (`0xEC`) default value (59 * 128 B = 7552 B).
pub const MTPS_DEFAULT: u8 = 0x3B;

// PHYstatus (`0x6C`) bits.
pub const PHYSTAT_FULL_DUP: u32 = 1 << 0;
pub const PHYSTAT_LINK: u32 = 1 << 1;
pub const PHYSTAT_10M: u32 = 1 << 2;
pub const PHYSTAT_100M: u32 = 1 << 3;
pub const PHYSTAT_1000M: u32 = 1 << 4;
pub const PHYSTAT_2500M: u32 = 1 << 10;

// Descriptor `opts1` bitfields (16-byte standard Realtek descriptor).
pub const DESC_OWN: u32 = 1 << 31;
pub const DESC_EOR: u32 = 1 << 30;
pub const DESC_FS: u32 = 1 << 29;
pub const DESC_LS: u32 = 1 << 28;
pub const DESC_RX_RES: u32 = 1 << 21;
pub const DESC_LEN_MASK: u32 = 0x3FFF;

/// Minimum Ethernet frame payload length before the 4-byte FCS (64 bytes on wire).
pub const ETH_MIN_FRAME: usize = 60;
/// Ethernet frame header length.
pub const ETH_HDR_LEN: usize = 14;
/// Ethernet FCS (CRC32) appended by Realtek hardware into RX DMA buffers.
pub const ETH_FCS_LEN: usize = 4;

/// Number of RX and TX descriptors in each ring (matches `e1000e`).
pub const DESC_COUNT: usize = 32;
/// Per-descriptor DMA packet buffer size (2 KiB).
pub const BUF_SIZE: usize = 2048;

/// Standard 16-byte Realtek RX/TX DMA descriptor.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Desc {
    pub opts1: u32,
    pub opts2: u32,
    pub addr: u64,
}

const _: () = assert!(core::mem::size_of::<Desc>() == 16);

/// Decoded state of one polled RX descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RxStatus {
    /// Still owned by NIC hardware (`DESC_OWN == 1`).
    Pending,
    /// Completed with error, non-single-fragment, or invalid length.
    Error,
    /// Completed single-fragment Ethernet frame of `len` bytes (FCS already stripped).
    Frame(usize),
}

/// Returns `true` when `(vendor, device)` matches Realtek RTL8125 (`10ec:8125`).
#[inline]
pub const fn is_r8125_id(vendor: u16, device: u16) -> bool {
    vendor == REALTEK_VENDOR && device == RTL8125_DEVICE
}

/// Returns `true` when PCI config offset `0x08` (`Class/Subclass/ProgIF/RevID`) is a standard
/// Ethernet controller (`class = 0x02, subclass = 0x00, prog_if = 0x00`).
#[inline]
pub const fn is_ethernet_class(class_reg: u32) -> bool {
    (class_reg >> 8) == PCI_CLASS_ETHERNET
}

/// Extract the PCI revision ID (low byte of config offset `0x08`).
#[inline]
pub const fn pci_rev_id(class_reg: u32) -> u8 {
    (class_reg & 0xFF) as u8
}

/// Decode one BAR entry starting at `idx` (`0..6`) from the 6 raw PCI BAR dwords (`0x10..=0x24`).
/// Returns `Some((base_addr, is_io, next_idx))` when the BAR is populated (non-zero address).
pub const fn decode_bar(bars: &[u32; 6], idx: usize) -> Option<(u64, bool, usize)> {
    if idx >= 6 {
        return None;
    }
    let lo = bars[idx];
    if lo == 0 || lo == 0xFFFF_FFFF {
        return None;
    }
    if (lo & 1) != 0 {
        let io = (lo & !0x3u32) as u64;
        if io == 0 {
            return None;
        }
        Some((io, true, idx + 1))
    } else {
        let mem_type = (lo >> 1) & 0x3;
        if mem_type == 2 {
            // 64-bit MMIO BAR consumes `idx` and `idx + 1`.
            if idx + 1 >= 6 {
                return None;
            }
            let hi = bars[idx + 1];
            let pa = ((hi as u64) << 32) | ((lo & !0xFu32) as u64);
            if pa == 0 {
                return None;
            }
            Some((pa, false, idx + 2))
        } else {
            let pa = (lo & !0xFu32) as u64;
            if pa == 0 {
                return None;
            }
            Some((pa, false, idx + 1))
        }
    }
}

/// Select the primary register BAR `(base_addr, bar_idx, is_io)` from PCI BAR0..BAR5.
///
/// For Realtek controllers (`10ec:*`), checks BAR2 MMIO first (where RTL8125/8168 map their
/// 64 KiB register space, avoiding BAR0 I/O and BAR4 MSI-X), then falls back to any MMIO BAR
/// (preferring lower indices), and finally to an I/O BAR. For all other vendors, selects the
/// first populated MMIO BAR or falls back to the first populated I/O BAR (e.g. legacy virtio-net).
pub const fn select_primary_bar(vendor: u16, bars: &[u32; 6]) -> (u64, u8, bool) {
    if vendor == REALTEK_VENDOR {
        if let Some((pa, false, _)) = decode_bar(bars, 2) {
            return (pa, 2, false);
        }
    }
    let mut first_io: Option<(u64, u8)> = None;
    let mut i = 0usize;
    while i < 6 {
        let lo = bars[i];
        let step = if (lo & 1) == 0 && ((lo >> 1) & 0x3) == 2 {
            2
        } else {
            1
        };
        if let Some((addr, is_io, next)) = decode_bar(bars, i) {
            if !is_io {
                return (addr, i as u8, false);
            } else if first_io.is_none() {
                first_io = Some((addr, i as u8));
            }
            i = next;
        } else {
            i += step;
        }
    }
    match first_io {
        Some((addr, idx)) => (addr, idx, true),
        None => (0, 0, false),
    }
}

/// Decode the 6-byte hardware MAC address from `IDR0` (`0x00`) and `IDR4` (`0x04`).
#[inline]
pub const fn decode_mac(idr0: u32, idr4: u32) -> [u8; 6] {
    [
        idr0 as u8,
        (idr0 >> 8) as u8,
        (idr0 >> 16) as u8,
        (idr0 >> 24) as u8,
        idr4 as u8,
        (idr4 >> 8) as u8,
    ]
}

/// Returns `true` when `mac` is a usable unicast hardware MAC (not all-zero, not all-FF,
/// and multicast bit 0 of byte 0 is clear).
#[inline]
pub const fn mac_is_valid(mac: &[u8; 6]) -> bool {
    let all_zero =
        mac[0] == 0 && mac[1] == 0 && mac[2] == 0 && mac[3] == 0 && mac[4] == 0 && mac[5] == 0;
    let all_ff = mac[0] == 0xFF
        && mac[1] == 0xFF
        && mac[2] == 0xFF
        && mac[3] == 0xFF
        && mac[4] == 0xFF
        && mac[5] == 0xFF;
    !all_zero && !all_ff && (mac[0] & 1) == 0
}

/// Decode `PHYstatus` (`0x6C`) into `(link_up, speed_mbps)`.
#[inline]
pub const fn decode_phy_status(phystat: u32) -> (bool, u16) {
    if (phystat & PHYSTAT_LINK) == 0 {
        return (false, 0);
    }
    let speed = if (phystat & PHYSTAT_2500M) != 0 {
        2500
    } else if (phystat & PHYSTAT_1000M) != 0 {
        1000
    } else if (phystat & PHYSTAT_100M) != 0 {
        100
    } else if (phystat & PHYSTAT_10M) != 0 {
        10
    } else {
        0
    };
    (true, speed)
}

/// Recommended `TxConfig` (`0x40`) value for polling RTL8125 operation.
#[inline]
pub const fn tx_config_val() -> u32 {
    TXCFG_IFG_STD | TXCFG_MAX_DMA_UNLIMITED | TXCFG_AUTO_FIFO
}

/// Recommended `RxConfig` (`0x44`) value for polling RTL8125 operation (unicast + broadcast,
/// store-and-forward, unlimited DMA burst, single RX queue).
#[inline]
pub const fn rx_config_val() -> u32 {
    RXCFG_FETCH_DFLT_8125
        | RXCFG_FIFO_NONE
        | RXCFG_EARLY_OFF_V2
        | RXCFG_MAX_DMA_UNLIMITED
        | RXCFG_AB
        | RXCFG_APM
}

/// Validate a TX Ethernet frame length (`14..=NET_FRAME_MAX`) and return the wire-padded length
/// (`max(frame_len, 60)` so short frames are zero-padded before hardware appends the 4-byte FCS).
#[inline]
pub const fn tx_pad_len(frame_len: usize) -> Option<usize> {
    if frame_len < ETH_HDR_LEN || frame_len > NET_FRAME_MAX {
        return None;
    }
    if frame_len < ETH_MIN_FRAME {
        Some(ETH_MIN_FRAME)
    } else {
        Some(frame_len)
    }
}

/// Compute `opts1` for an armed RX descriptor at ring index `idx`.
#[inline]
pub const fn rx_arm_opts1(idx: usize, ring_len: usize, buf_size: usize) -> u32 {
    let eor = if idx + 1 == ring_len { DESC_EOR } else { 0 };
    DESC_OWN | eor | ((buf_size as u32) & DESC_LEN_MASK)
}

/// Compute `opts1` for a single-descriptor TX frame at ring index `idx`.
#[inline]
pub const fn tx_opts1(idx: usize, ring_len: usize, tx_len: usize) -> u32 {
    let eor = if idx + 1 == ring_len { DESC_EOR } else { 0 };
    DESC_OWN | eor | DESC_FS | DESC_LS | ((tx_len as u32) & DESC_LEN_MASK)
}

/// Decode a polled RX descriptor's `opts1` word.
///
/// Strips the 4-byte Ethernet FCS appended by Realtek hardware and rejects descriptors with
/// `DESC_RX_RES`, partial fragments (missing `FS|LS`), or out-of-range lengths.
#[inline]
pub const fn decode_rx_opts1(opts1: u32, buf_size: usize) -> RxStatus {
    if (opts1 & DESC_OWN) != 0 {
        return RxStatus::Pending;
    }
    if (opts1 & DESC_RX_RES) != 0 {
        return RxStatus::Error;
    }
    if (opts1 & (DESC_FS | DESC_LS)) != (DESC_FS | DESC_LS) {
        return RxStatus::Error;
    }
    let raw_len = (opts1 & DESC_LEN_MASK) as usize;
    if raw_len < ETH_HDR_LEN + ETH_FCS_LEN || raw_len > buf_size {
        return RxStatus::Error;
    }
    let frame_len = raw_len - ETH_FCS_LEN;
    if frame_len > NET_FRAME_MAX {
        return RxStatus::Error;
    }
    RxStatus::Frame(frame_len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pci_id_and_class_detection() {
        assert!(is_r8125_id(0x10EC, 0x8125));
        assert!(!is_r8125_id(0x10EC, 0x8168));
        assert!(!is_r8125_id(0x8086, 0x10D3));

        // Class 0x02, Subclass 0x00, ProgIF 0x00, Rev 0x05 -> 0x0200_0005.
        assert!(is_ethernet_class(0x0200_0005));
        assert_eq!(pci_rev_id(0x0200_0005), 0x05);
        // Wi-Fi / other network controller (class 0x02, subclass 0x80) is not 0x020000.
        assert!(!is_ethernet_class(0x0280_0001));
        assert!(!is_ethernet_class(0x0108_0200));
    }

    #[test]
    fn bar_selection_prefers_bar2_for_realtek_and_mmio_for_others() {
        // Realtek RTL8125 typical layout: BAR0 = I/O 0xE001, BAR2/3 = 64-bit MMIO 0xF660_0004,
        // BAR4/5 = 64-bit MSI-X 0xF661_0004.
        let r8125_bars = [0x0000_E001, 0, 0xF660_0004, 0x0000_0000, 0xF661_0004, 0];
        assert_eq!(
            select_primary_bar(REALTEK_VENDOR, &r8125_bars),
            (0xF660_0000, 2, false)
        );

        // High 64-bit MMIO address above 4 GiB in BAR2/3.
        let high_bars = [0x0000_E001, 0, 0x8000_0004, 0x0000_00FC, 0, 0];
        assert_eq!(
            select_primary_bar(REALTEK_VENDOR, &high_bars),
            (0x00FC_8000_0000, 2, false)
        );

        // Intel e1000e: 32-bit MMIO in BAR0.
        let e1000e_bars = [0xFEBC_0000, 0, 0x0000_C001, 0, 0, 0];
        assert_eq!(
            select_primary_bar(0x8086, &e1000e_bars),
            (0xFEBC_0000, 0, false)
        );

        // Legacy virtio-net-pci: I/O BAR0 only.
        let virtio_bars = [0x0000_C041, 0, 0, 0, 0, 0];
        assert_eq!(
            select_primary_bar(0x1AF4, &virtio_bars),
            (0x0000_C040, 0, true)
        );

        // All empty.
        assert_eq!(select_primary_bar(REALTEK_VENDOR, &[0; 6]), (0, 0, false));
    }

    #[test]
    fn phy_status_and_mac_decoding() {
        assert_eq!(decode_phy_status(0), (false, 0));
        assert_eq!(decode_phy_status(PHYSTAT_2500M), (false, 0));
        assert_eq!(
            decode_phy_status(PHYSTAT_LINK | PHYSTAT_FULL_DUP | PHYSTAT_2500M),
            (true, 2500)
        );
        assert_eq!(
            decode_phy_status(PHYSTAT_LINK | PHYSTAT_FULL_DUP | PHYSTAT_1000M),
            (true, 1000)
        );
        assert_eq!(decode_phy_status(PHYSTAT_LINK | PHYSTAT_100M), (true, 100));
        assert_eq!(decode_phy_status(PHYSTAT_LINK | PHYSTAT_10M), (true, 10));

        let mac = decode_mac(0x4433_2210, 0x0000_6655);
        assert_eq!(mac, [0x10, 0x22, 0x33, 0x44, 0x55, 0x66]);
        assert!(mac_is_valid(&mac));
        assert!(!mac_is_valid(&[0; 6]));
        assert!(!mac_is_valid(&[0xFF; 6]));
        // Multicast bit set.
        assert!(!mac_is_valid(&[0x01, 0x22, 0x33, 0x44, 0x55, 0x66]));
    }

    #[test]
    fn tx_rx_descriptor_encoding_and_decoding() {
        assert_eq!(tx_pad_len(13), None);
        assert_eq!(tx_pad_len(14), Some(60));
        assert_eq!(tx_pad_len(42), Some(60));
        assert_eq!(tx_pad_len(60), Some(60));
        assert_eq!(tx_pad_len(1514), Some(1514));
        assert_eq!(tx_pad_len(NET_FRAME_MAX), Some(NET_FRAME_MAX));
        assert_eq!(tx_pad_len(NET_FRAME_MAX + 1), None);

        // Ring wrap bit (EOR) set only on the last descriptor.
        assert_eq!(
            rx_arm_opts1(0, DESC_COUNT, BUF_SIZE),
            DESC_OWN | (BUF_SIZE as u32)
        );
        assert_eq!(
            rx_arm_opts1(DESC_COUNT - 1, DESC_COUNT, BUF_SIZE),
            DESC_OWN | DESC_EOR | (BUF_SIZE as u32)
        );
        assert_eq!(
            tx_opts1(DESC_COUNT - 1, DESC_COUNT, 60),
            DESC_OWN | DESC_EOR | DESC_FS | DESC_LS | 60
        );

        // RX decode: pending, error, fragmented, runt, oversized, valid frame with 4B FCS trimmed.
        assert_eq!(decode_rx_opts1(DESC_OWN | 64, BUF_SIZE), RxStatus::Pending);
        assert_eq!(
            decode_rx_opts1(DESC_FS | DESC_LS | DESC_RX_RES | 64, BUF_SIZE),
            RxStatus::Error
        );
        assert_eq!(decode_rx_opts1(DESC_FS | 64, BUF_SIZE), RxStatus::Error);
        assert_eq!(
            decode_rx_opts1(DESC_FS | DESC_LS | 17, BUF_SIZE),
            RxStatus::Error
        );
        assert_eq!(
            decode_rx_opts1(DESC_FS | DESC_LS | 64, BUF_SIZE),
            RxStatus::Frame(60)
        );
        assert_eq!(
            decode_rx_opts1(DESC_FS | DESC_LS | ((NET_FRAME_MAX + 4) as u32), BUF_SIZE),
            RxStatus::Frame(NET_FRAME_MAX)
        );
        assert_eq!(
            decode_rx_opts1(DESC_FS | DESC_LS | ((NET_FRAME_MAX + 5) as u32), BUF_SIZE),
            RxStatus::Error
        );
    }
}
