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
pub const REG_INT_CFG0_8125: usize = 0x34;
pub const REG_CHIP_CMD: usize = 0x37;
pub const REG_IMR0_8125: usize = 0x38;
pub const REG_ISR0_8125: usize = 0x3C;
pub const REG_TX_CONFIG: usize = 0x40;
pub const REG_RX_CONFIG: usize = 0x44;
pub const REG_CFG9346: usize = 0x50;
pub const REG_CONFIG1: usize = 0x52;
pub const REG_CONFIG2: usize = 0x53;
pub const REG_CONFIG5: usize = 0x56;
pub const REG_PHY_STATUS: usize = 0x6C;
/// RTL8125 16-bit transmit doorbell register (`TxPoll_8125` / OpenBSD `RGE_TXSTART`).
pub const REG_TPPOLL_8125: usize = 0x90;
/// Indirect MAC OCP access register (`OCPDR`, 32-bit).
pub const REG_OCPDR: usize = 0xB0;
/// Microcontroller / OOB & shared-FIFO status register (`MCU`, 8-bit).
pub const REG_MCU: usize = 0xD3;
pub const REG_RX_MAX_SIZE: usize = 0xDA;
pub const REG_CPLUS_CMD: usize = 0xE0;
pub const REG_RDSAR_LO: usize = 0xE4;
pub const REG_RDSAR_HI: usize = 0xE8;
pub const REG_MTPS: usize = 0xEC;
pub const REG_MISC: usize = 0xF0;
/// RTL8125 common init control word (`RTL_W16(0x382, 0x221b)`).
pub const REG_382_8125: usize = 0x382;
/// RTL8125B interrupt mitigation table range (`0xA00..0xA80`, zeroed to disable coalescing).
pub const REG_INT_MITI_START_8125: usize = 0x0A00;
pub const REG_INT_MITI_END_8125: usize = 0x0A80;
pub const REG_RSS_CTRL_8125: usize = 0x4500;
/// RTL8125 queue-number control register (`0` = single RX/TX queue 0).
pub const REG_Q_NUM_CTRL_8125: usize = 0x4800;

// ChipCmd (`0x37`) bits.
pub const CMD_TX_ENB: u8 = 1 << 2;
pub const CMD_RX_ENB: u8 = 1 << 3;
pub const CMD_RESET: u8 = 1 << 4;

// TxPoll_8125 (`0x90`, 16-bit) bits: bit 0 kicks normal-priority queue 0 (unlike legacy RTL8168
// `TxPoll` at `0x38` which used 8-bit `0x40`). Both Linux `r8169` (`RTL_W16(TxPoll_8125, BIT(0))`)
// and OpenBSD/FreeBSD `if_rge` (`RGE_WRITE_2(RGE_TXSTART, 0x0001)`) perform a 16-bit write.
pub const TPPOLL_NPQ_8125: u16 = 1 << 0;

// Cfg9346 (`0x50`) values.
pub const CFG9346_LOCK: u8 = 0x00;
pub const CFG9346_UNLOCK: u8 = 0xC0;

// Config1/2/5 bits cleared during polling init to prevent PM/ASPM/ClkReq stalls.
pub const CFG1_PM_EN: u8 = 0x10;
pub const CFG2_CLKREQ_EN: u8 = 1 << 7;
pub const CFG5_ASPM_EN: u8 = 1 << 0;

// MCU (`0xD3`) bits.
pub const MCU_LINK_LIST_RDY: u8 = 1 << 1;
pub const MCU_NOW_IS_OOB: u8 = 1 << 7;

// Indirect MAC OCP (`OCPDR = 0xB0`) constants & RTL8125B register addresses.
pub const OCPAR_WRITE_FLAG: u32 = 1 << 31;
pub const OCP_LL_SHARE_FIFO: u16 = 0xE8DE;
pub const OCP_LL_SHARE_FIFO_DIS: u16 = 1 << 14;
pub const OCP_FIFO_INIT_1: u16 = 0xC0AA;
pub const OCP_FIFO_INIT_1_VAL: u16 = 0x07D0;
pub const OCP_FIFO_INIT_2: u16 = 0xC0A6;
pub const OCP_FIFO_INIT_2_VAL: u16 = 0x0150;
pub const OCP_FIFO_INIT_3: u16 = 0xC01E;
pub const OCP_FIFO_INIT_3_VAL: u16 = 0x5555;
pub const OCP_UPS_CTRL: u16 = 0xD40A;
pub const OCP_UPS_EN: u16 = 0x0010;
pub const OCP_L12_CTRL: u16 = 0xE092;
pub const OCP_L12_MASK: u16 = 0x00FF;
/// MAC OCP `0xEB58`: bit 0 enables the new 32-byte TX descriptor format; clear for 16-byte `Desc`.
pub const OCP_TX_DESC_FMT: u16 = 0xEB58;
pub const OCP_TX_DESC_FMT_NEW: u16 = 0x0001;

pub const REG_382_8125_VAL: u16 = 0x221B;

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
/// Pause-slot enable on RTL8125B (`RX_PAUSE_SLOT_ON`, same bit position as `RX_EARLY_OFF_V2`).
pub const RXCFG_PAUSE_SLOT_ON: u32 = 1 << 11;
pub const RXCFG_EARLY_OFF_V2: u32 = RXCFG_PAUSE_SLOT_ON;
pub const RXCFG_FIFO_NONE: u32 = 7 << 13;
/// RTL8125 Type-3 (32-byte) RX descriptor enable bit in `RxConfig` (must stay 0 for 16-byte `Desc`).
pub const RXCFG_DESC_V3: u32 = 1 << 24;
pub const RXCFG_FETCH_DFLT_8125: u32 = 8 << 27;

// ISR0_8125 (`0x3C`, 32-bit) RX status/overflow bits.
pub const ISR0_ROK: u32 = 1 << 0;
pub const ISR0_RER: u32 = 1 << 1;
pub const ISR0_RDU: u32 = 1 << 4;
pub const ISR0_FOVW: u32 = 1 << 6;
/// RX ring-stall / overflow status bits cleared after re-arming RX descriptors.
pub const ISR0_RX_OVERFLOW_MASK: u32 = ISR0_RDU | ISR0_FOVW;
/// All RX-related `ISR0_8125` status bits safe to acknowledge during polling.
pub const ISR0_RX_ACK_MASK: u32 = ISR0_ROK | ISR0_RER | ISR0_RDU | ISR0_FOVW;

// MISC (`0xF0`) bits.
pub const MISC_RXDV_GATED_EN: u32 = 1 << 19;

// MTPS (`0xEC`) standard-MTU value (`0x3F`, matches Linux `r8169` `MaxTxPacketSize`).
pub const MTPS_DEFAULT: u8 = 0x3F;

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

/// Number of RX and TX descriptors in each ring (64 slots x 2 KiB = 128 KiB per direction;
/// 64 * 16 B = 1024 B descriptor ring fits in a single 4 KiB page and absorbs high-rate bursts).
pub const DESC_COUNT: usize = 64;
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

/// Encode an indirect MAC OCP read command word for `OCPDR` (`0xB0`).
///
/// Register addresses must be 16-bit aligned (`reg & 1 == 0`), matching Linux `r8169`
/// (`rtl_ocp_reg_failure`).
#[inline]
pub const fn ocp_read_cmd(reg: u16) -> Option<u32> {
    if (reg & 1) != 0 {
        return None;
    }
    Some((reg as u32) << 15)
}

/// Encode an indirect MAC OCP write command word for `OCPDR` (`0xB0`).
#[inline]
pub const fn ocp_write_cmd(reg: u16, data: u16) -> Option<u32> {
    if (reg & 1) != 0 {
        return None;
    }
    Some(OCPAR_WRITE_FLAG | ((reg as u32) << 15) | (data as u32))
}

/// Rate-limit predicate for TX error diagnostics: log the first 8 errors, then every 64th.
#[inline]
pub const fn should_log_tx_err(err_num: u64) -> bool {
    err_num <= 8 || (err_num & 63) == 0
}

/// Rate-limit predicate for RX error diagnostics: log the first 8 errors, then every 64th.
#[inline]
pub const fn should_log_rx_err(err_num: u64) -> bool {
    err_num <= 8 || (err_num & 63) == 0
}

/// Recommended `TxConfig` (`0x40`) value for polling RTL8125 operation.
#[inline]
pub const fn tx_config_val() -> u32 {
    TXCFG_IFG_STD | TXCFG_MAX_DMA_UNLIMITED | TXCFG_AUTO_FIFO
}

/// Pre-enable `RxConfig` (`0x44`) DMA/fetch/pause-slot value written while `CFG9346` is unlocked
/// and BEFORE `ChipCmd.RE` is enabled (explicitly leaves `RXCFG_DESC_V3` and accept bits clear).
#[inline]
pub const fn rx_config_base_val() -> u32 {
    RXCFG_FETCH_DFLT_8125 | RXCFG_PAUSE_SLOT_ON | RXCFG_MAX_DMA_UNLIMITED
}

/// Recommended `RxConfig` (`0x44`) value for polling RTL8125B operation (unicast + broadcast,
/// unlimited DMA burst, pause-slot enable, default 8125 fetch count, single 16-byte RX queue).
#[inline]
pub const fn rx_config_val() -> u32 {
    rx_config_base_val() | RXCFG_AB | RXCFG_APM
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

/// Find the oldest completed (`DESC_OWN == 0`) RX descriptor slot starting at `rx_cur`.
///
/// When `opts1_ring[rx_cur]` already has `DESC_OWN == 0`, returns `Some(rx_cur)` immediately.
/// If `rx_cur` is still owned by hardware (`DESC_OWN != 0`) while a contiguous arc `[A..=B]` of
/// completed descriptors exists elsewhere in the circular ring (for example if RTL8125B's
/// 8-descriptor prefetch / `RDU` recovery resumed at `A != rx_cur`), scanning forward from
/// `rx_cur` across the `DESC_OWN != 0` complement is guaranteed to hit `A` (the oldest unread
/// frame in FIFO order) first. Returns `None` when all `DESC_COUNT` descriptors are pending.
#[inline]
pub const fn find_ready_rx_slot(opts1_ring: &[u32; DESC_COUNT], rx_cur: usize) -> Option<usize> {
    let start = rx_cur % DESC_COUNT;
    let mut step = 0usize;
    while step < DESC_COUNT {
        let idx = (start + step) % DESC_COUNT;
        if (opts1_ring[idx] & DESC_OWN) == 0 {
            return Some(idx);
        }
        step += 1;
    }
    None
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
        // Hardware checksum/protocol/broadcast/unicast/EOR status bits must NOT cause drops.
        let status_flags =
            DESC_EOR | DESC_FS | DESC_LS | (1 << 26) | (1 << 25) | (3 << 17) | (7 << 14);
        assert_eq!(
            decode_rx_opts1(status_flags | 346, BUF_SIZE),
            RxStatus::Frame(342)
        );
    }

    #[test]
    fn ocp_commands_and_rtl8125b_config_bits() {
        assert_eq!(ocp_read_cmd(0xEB59), None);
        assert_eq!(ocp_write_cmd(0xEB59, 0), None);
        assert_eq!(ocp_read_cmd(OCP_TX_DESC_FMT), Some(0xEB58u32 << 15));
        assert_eq!(
            ocp_write_cmd(OCP_FIFO_INIT_1, OCP_FIFO_INIT_1_VAL),
            Some(OCPAR_WRITE_FLAG | (0xC0AAu32 << 15) | 0x07D0)
        );
        assert_eq!(TPPOLL_NPQ_8125, 0x0001u16);
        assert_eq!(MTPS_DEFAULT, 0x3F);
        assert_eq!(
            tx_config_val(),
            TXCFG_IFG_STD | TXCFG_MAX_DMA_UNLIMITED | TXCFG_AUTO_FIFO
        );
        assert_eq!(
            rx_config_base_val(),
            RXCFG_FETCH_DFLT_8125 | RXCFG_PAUSE_SLOT_ON | RXCFG_MAX_DMA_UNLIMITED
        );
        assert_eq!(rx_config_base_val() & RXCFG_DESC_V3, 0);
        assert_eq!(rx_config_base_val() & (RXCFG_AB | RXCFG_APM | RXCFG_AM), 0);
        assert_eq!(
            rx_config_val(),
            RXCFG_FETCH_DFLT_8125
                | RXCFG_PAUSE_SLOT_ON
                | RXCFG_MAX_DMA_UNLIMITED
                | RXCFG_AB
                | RXCFG_APM
        );
        assert_eq!(rx_config_val() & RXCFG_DESC_V3, 0);
        assert_eq!(ISR0_RX_OVERFLOW_MASK, ISR0_RDU | ISR0_FOVW);
        assert!(should_log_tx_err(1));
        assert!(should_log_tx_err(8));
        assert!(!should_log_tx_err(9));
        assert!(should_log_tx_err(64));
        assert!(!should_log_tx_err(65));
        assert!(should_log_rx_err(1));
        assert!(should_log_rx_err(8));
        assert!(!should_log_rx_err(9));
        assert!(should_log_rx_err(64));
    }

    #[test]
    fn find_ready_rx_slot_heals_skipped_descriptors_and_wraps_fifo_at_64() {
        assert_eq!(DESC_COUNT, 64);

        // 1. All 64 descriptors owned by hardware -> None.
        let mut ring = [DESC_OWN | (BUF_SIZE as u32); DESC_COUNT];
        ring[DESC_COUNT - 1] |= DESC_EOR;
        for cur in [0usize, 7, 31, 63] {
            assert_eq!(find_ready_rx_slot(&ring, cur), None);
        }

        // 2. Normal in-sync completion at `rx_cur` -> returns `rx_cur` immediately.
        let mut r_sync = ring;
        r_sync[63] = DESC_EOR | DESC_FS | DESC_LS | 64;
        r_sync[0] = DESC_FS | DESC_LS | 64;
        assert_eq!(find_ready_rx_slot(&r_sync, 63), Some(63));

        // 3. 8-descriptor prefetch / RDU skip: `rx_cur = 24` still `DESC_OWN`, hardware wrote
        //    7 replies into `32..=38` -> must locate oldest slot `32` immediately without waiting
        //    for all 64 slots to wrap back to `24`.
        let mut r_skip = ring;
        for slot in 32..=38 {
            r_skip[slot] = DESC_FS | DESC_LS | 102;
        }
        assert_eq!(find_ready_rx_slot(&r_skip, 24), Some(32));

        // 4. Contiguous completed arc wrapping across `63 -> 0` (`[60..=63, 0..=2]`) while
        //    `rx_cur` sits anywhere in the `DESC_OWN` complement (`3..=59`) -> must always return
        //    the oldest slot `60` first so draining proceeds in strict FIFO order `60..63, 0..2`.
        let mut r_wrap = ring;
        for &slot in &[60usize, 61, 62, 63, 0, 1, 2] {
            let eor = if slot + 1 == DESC_COUNT { DESC_EOR } else { 0 };
            r_wrap[slot] = eor | DESC_FS | DESC_LS | 102;
        }
        for cur in [3usize, 8, 32, 59] {
            assert_eq!(find_ready_rx_slot(&r_wrap, cur), Some(60));
        }

        // 5. Full 64-descriptor ring (`OWN == 0` everywhere) -> starts right at `rx_cur`.
        let r_full = [DESC_FS | DESC_LS | 64; DESC_COUNT];
        assert_eq!(find_ready_rx_slot(&r_full, 19), Some(19));
    }
}
