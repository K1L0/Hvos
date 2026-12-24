//! Pure `#![no_std]` Intel/AMD High Definition Audio (HDA, PCI class `0x040300`) register
//! definitions, CORB/RIRB size selection, BDL descriptor layout, codec verb builders, widget
//! capability & pin default-configuration decoders, and analog-preferred output route scoring.
//!
//! Kept hardware-I/O free so every register calculation, verb bitfield, pin priority rule, and
//! cyclic DMA ring wrap edge case is unit-tested on the host (`cargo test -p virtio-modern`).

/// PCI class/subclass/prog-if code for High Definition Audio (`0x040300`).
pub const PCI_CLASS_HDA: u32 = 0x04_03_00;

/// AMD FCH / Family 17h/19h HD Audio vendor ID (onboard Realtek analog controller on AM5).
pub const VENDOR_AMD: u16 = 0x1022;
/// Intel HD Audio vendor ID (including QEMU `intel-hda` / `ich9-intel-hda`).
pub const VENDOR_INTEL: u16 = 0x8086;

// HDA Controller global MMIO registers (BAR0, 16 KiB window).
pub const REG_GCAP: usize = 0x00;
pub const REG_VMIN: usize = 0x02;
pub const REG_VMAJ: usize = 0x03;
pub const REG_GCTL: usize = 0x08;
pub const REG_WAKEEN: usize = 0x0C;
pub const REG_STATESTS: usize = 0x0E;
pub const REG_INTCTL: usize = 0x20;
pub const REG_INTSTS: usize = 0x24;
pub const REG_SSYNC: usize = 0x34;
pub const REG_CORBLBASE: usize = 0x40;
pub const REG_CORBUBASE: usize = 0x44;
pub const REG_CORBWP: usize = 0x48;
pub const REG_CORBRP: usize = 0x4A;
pub const REG_CORBCTL: usize = 0x4C;
pub const REG_CORBSTS: usize = 0x4D;
pub const REG_CORBSIZE: usize = 0x4E;
pub const REG_RIRBLBASE: usize = 0x50;
pub const REG_RIRBUBASE: usize = 0x54;
pub const REG_RIRBWP: usize = 0x58;
pub const REG_RINTCNT: usize = 0x5A;
pub const REG_RIRBCTL: usize = 0x5C;
pub const REG_RIRBSTS: usize = 0x5D;
pub const REG_RIRBSIZE: usize = 0x5E;
pub const REG_DPLBASE: usize = 0x70;
pub const REG_DPUBASE: usize = 0x74;

// GCTL (`0x08`) bits.
pub const GCTL_CRST: u32 = 1 << 0;

// CORB / RIRB control & reset bits.
pub const CORBRP_RST: u16 = 1 << 15;
pub const CORBCTL_RUN: u8 = 1 << 1;
pub const RIRBWP_RST: u16 = 1 << 15;
pub const RIRBCTL_DMAEN: u8 = 1 << 1;
pub const RIRBSTS_CLEAR: u8 = 0x05;

// Stream descriptor offsets relative to `output_stream_base(gcap)`.
pub const SD_CTL: usize = 0x00;
pub const SD_STS: usize = 0x03;
pub const SD_LPIB: usize = 0x04;
pub const SD_CBL: usize = 0x08;
pub const SD_LVI: usize = 0x0C;
pub const SD_FIFOS: usize = 0x10;
pub const SD_FMT: usize = 0x12;
pub const SD_BDPL: usize = 0x18;
pub const SD_BDPU: usize = 0x1C;

// SD_CTL (24-bit low field of 32-bit read/write, upper 8 bits are SD_STS).
pub const SD_CTL_SRST: u32 = 1 << 0;
pub const SD_CTL_RUN: u32 = 1 << 1;
pub const SD_CTL_STRM_SHIFT: u32 = 20;
pub const SD_STS_CLEAR: u8 = 0x1C;

/// Stream tag assigned to Output Stream 0 (`1..=15`; `0` is reserved/unused in HDA).
pub const OUTPUT_STREAM_TAG: u8 = 1;
/// 48 kHz (`BASE=0`, `MULT=0`, `DIV=0`), 16-bit (`BITS=1`), 2-channel (`CHAN=1`).
pub const FMT_48KHZ_16BIT_STEREO: u16 = 0x0011;

/// Number of cyclic BDL entries and per-entry byte size (32 * 2048 B = 64 KiB DMA buffer).
pub const BDL_ENTRIES: usize = 32;
pub const SLOT_BYTES: usize = 2048;
pub const DMA_BYTES: usize = BDL_ENTRIES * SLOT_BYTES;
/// Pre-roll threshold before setting `SD_CTL.RUN` (~21.3 ms at 48 kHz stereo S16_LE).
pub const PREROLL_BYTES: usize = SLOT_BYTES * 2;
/// Silence guard written ahead of `write_pos` so pauses never replay stale ring samples.
pub const SILENCE_GUARD_BYTES: usize = SLOT_BYTES;

// HDA codec verb codes.
pub const VERB_GET_PARAM: u16 = 0xF00;
pub const VERB_GET_CONN_LIST: u16 = 0xF02;
pub const VERB_GET_PIN_SENSE: u16 = 0xF09;
pub const VERB_GET_CONFIG_DEFAULT: u16 = 0xF1C;
pub const VERB_SET_CONN_SELECT: u16 = 0x701;
pub const VERB_SET_POWER_STATE: u16 = 0x705;
pub const VERB_SET_STREAM_CHAN: u16 = 0x706;
pub const VERB_SET_PIN_CTL: u16 = 0x707;
pub const VERB_SET_EAPD_BTL: u16 = 0x70C;
pub const VERB_SET_DIGI_CONV1: u16 = 0x70D;
pub const VERB_SET_CONV_FMT_4: u8 = 0x2;
pub const VERB_SET_AMP_GAIN_4: u8 = 0x3;

// `GET_PARAM` parameter IDs.
pub const PARAM_VENDOR_ID: u8 = 0x00;
pub const PARAM_NODE_COUNT: u8 = 0x04;
pub const PARAM_FN_GROUP_TYPE: u8 = 0x05;
pub const PARAM_AW_CAP: u8 = 0x09;
pub const PARAM_PIN_CAP: u8 = 0x0C;
pub const PARAM_CONN_LIST_LEN: u8 = 0x0E;
pub const PARAM_OUT_AMP_CAP: u8 = 0x12;

/// Audio Function Group type ID returned by `PARAM_FN_GROUP_TYPE`.
pub const FN_GROUP_AUDIO: u8 = 0x01;

// Audio Widget Types (`(aw_cap >> 20) & 0xF`).
pub const WTYPE_AUDIO_OUT: u8 = 0x0;
pub const WTYPE_AUDIO_IN: u8 = 0x1;
pub const WTYPE_AUDIO_MIX: u8 = 0x2;
pub const WTYPE_AUDIO_SEL: u8 = 0x3;
pub const WTYPE_PIN_COMPLEX: u8 = 0x4;

// Pin Default Configuration device types (`(cfg_def >> 20) & 0xF`).
pub const PIN_DEV_LINE_OUT: u8 = 0x0;
pub const PIN_DEV_SPEAKER: u8 = 0x1;
pub const PIN_DEV_HP_OUT: u8 = 0x2;
pub const PIN_DEV_SPDIF_OUT: u8 = 0x4;
pub const PIN_DEV_DIG_OTHER_OUT: u8 = 0x5;

// Pin widget control bits (`VERB_SET_PIN_CTL`).
pub const PIN_CTL_OUT_EN: u8 = 1 << 6;
pub const PIN_CTL_HP_EN: u8 = 1 << 7;

// Pin capability bits (`PARAM_PIN_CAP`).
pub const PIN_CAP_OUT: u32 = 1 << 4;
pub const PIN_CAP_HP: u32 = 1 << 3;
pub const PIN_CAP_HDMI: u32 = 1 << 7;
pub const PIN_CAP_EAPD: u32 = 1 << 16;
pub const PIN_CAP_DP: u32 = 1 << 24;

// Pin Sense bits (`VERB_GET_PIN_SENSE`).
pub const PIN_SENSE_PRESENCE: u32 = 1 << 31;
pub const PIN_SENSE_ELD_VALID: u32 = 1 << 30;

// EAPD/BTL bit (`VERB_SET_EAPD_BTL`).
pub const EAPD_ENABLE: u8 = 1 << 1;

// Digital converter enable bit (`VERB_SET_DIGI_CONV1`).
pub const DIGI_CONV_ENABLE: u8 = 1 << 0;

/// 16-byte HDA Buffer Descriptor List (BDL) entry.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BdlEntry {
    pub addr: u64,
    pub len: u32,
    pub ioc: u32,
}

const _: () = assert!(core::mem::size_of::<BdlEntry>() == 16);

/// 8-byte HDA Response Input Ring Buffer (RIRB) entry.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RirbEntry {
    pub response: u32,
    pub resp_ex: u32,
}

const _: () = assert!(core::mem::size_of::<RirbEntry>() == 8);

/// Returns `true` when PCI config offset `0x08` (`Class/Subclass/ProgIF/RevID`) identifies an
/// Intel/AMD High Definition Audio controller (`0x040300`).
#[inline]
pub const fn is_hda_class(class_reg: u32) -> bool {
    (class_reg >> 8) == PCI_CLASS_HDA
}

/// Probe priority for discovered class `0x040300` controllers (lower is tried first).
///
/// Prefers Intel/AMD motherboard analog HDA controllers (e.g. QEMU `intel-hda` / `ich9-intel-hda`
/// and AM5 `1022:15e3`/`1022:1487` Realtek audio) before discrete/integrated GPU HDMI audio
/// controllers (`1002:*`, `10de:*`), while still falling back to HDMI if no analog codec exists.
#[inline]
pub const fn controller_probe_rank(vendor: u16, device: u16) -> u8 {
    match vendor {
        VENDOR_INTEL => 0,
        VENDOR_AMD => {
            // AMD FCH / Family 17h/19h onboard HD Audio controllers (`15e3`, `1487`, `15c8`, `15e2`).
            if device == 0x15E3 || device == 0x1487 || device == 0x15C8 || device == 0x15E2 {
                0
            } else {
                1
            }
        }
        0x1002 | 0x10DE => 2, // AMD/NVIDIA GPU HDMI/DP audio
        _ => 1,
    }
}

/// Decoded `GCAP` (`0x00`) stream counts and 64-bit addressing capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gcap {
    pub oss: u8,
    pub iss: u8,
    pub bss: u8,
    pub addr64: bool,
}

/// Decode `GCAP` (`0x00`).
#[inline]
pub const fn decode_gcap(raw: u16) -> Gcap {
    Gcap {
        oss: ((raw >> 12) & 0x0F) as u8,
        iss: ((raw >> 8) & 0x0F) as u8,
        bss: ((raw >> 3) & 0x1F) as u8,
        addr64: (raw & 1) != 0,
    }
}

/// MMIO offset of Output Stream 0 (`SDn`) from `GCAP`: input streams occupy `0..ISS`, so Output
/// Stream 0 starts at `0x80 + 0x20 * ISS`. Returns `None` when `OSS == 0`.
#[inline]
pub const fn output_stream_base(gcap: u16) -> Option<usize> {
    let g = decode_gcap(gcap);
    if g.oss == 0 {
        return None;
    }
    Some(0x80 + 0x20 * (g.iss as usize))
}

/// Select the largest supported CORB/RIRB ring size `(size_code, entry_count)` from `CORBSIZE` /
/// `RIRBSIZE` capability bits `[7:4]`.
#[inline]
pub const fn select_ring_size(size_reg: u8) -> Option<(u8, usize)> {
    let cap = (size_reg >> 4) & 0x0F;
    if (cap & 0x04) != 0 {
        Some((0x02, 256))
    } else if (cap & 0x02) != 0 {
        Some((0x01, 16))
    } else if (cap & 0x01) != 0 {
        Some((0x00, 2))
    } else {
        None
    }
}

/// Build a 32-bit CORB command using a 12-bit verb and 8-bit payload.
#[inline]
pub const fn verb_12(codec: u8, nid: u8, verb: u16, payload: u8) -> u32 {
    (((codec & 0x0F) as u32) << 28)
        | ((nid as u32) << 20)
        | (((verb & 0x0FFF) as u32) << 8)
        | (payload as u32)
}

/// Build a 32-bit CORB command using a 4-bit verb and 16-bit payload.
#[inline]
pub const fn verb_4(codec: u8, nid: u8, verb: u8, payload: u16) -> u32 {
    (((codec & 0x0F) as u32) << 28)
        | ((nid as u32) << 20)
        | (((verb & 0x0F) as u32) << 16)
        | (payload as u32)
}

#[inline]
pub const fn verb_get_param(codec: u8, nid: u8, param: u8) -> u32 {
    verb_12(codec, nid, VERB_GET_PARAM, param)
}

#[inline]
pub const fn verb_get_pin_sense(codec: u8, nid: u8) -> u32 {
    verb_12(codec, nid, VERB_GET_PIN_SENSE, 0x00)
}

/// True when a `VERB_GET_PIN_SENSE` response reports an attached sink (Presence Detect).
#[inline]
pub const fn pin_sense_presence(raw: u32) -> bool {
    (raw & PIN_SENSE_PRESENCE) != 0
}

/// True when a `VERB_GET_PIN_SENSE` response reports a valid HDMI/DP ELD descriptor.
#[inline]
pub const fn pin_sense_eld_valid(raw: u32) -> bool {
    (raw & PIN_SENSE_ELD_VALID) != 0
}

/// True when a pin widget is a digital / HDMI / DisplayPort output pin.
#[inline]
pub const fn is_digital_pin(pin_cap: u32, pin_dev: u8) -> bool {
    pin_dev == PIN_DEV_DIG_OTHER_OUT
        || pin_dev == PIN_DEV_SPDIF_OUT
        || (pin_cap & (PIN_CAP_HDMI | PIN_CAP_DP)) != 0
}

#[inline]
pub const fn verb_set_power_d0(codec: u8, nid: u8) -> u32 {
    verb_12(codec, nid, VERB_SET_POWER_STATE, 0x00)
}

#[inline]
pub const fn verb_set_stream_chan(codec: u8, nid: u8, stream_tag: u8, channel: u8) -> u32 {
    verb_12(
        codec,
        nid,
        VERB_SET_STREAM_CHAN,
        ((stream_tag & 0x0F) << 4) | (channel & 0x0F),
    )
}

#[inline]
pub const fn verb_set_conv_fmt(codec: u8, nid: u8, fmt: u16) -> u32 {
    verb_4(codec, nid, VERB_SET_CONV_FMT_4, fmt)
}

#[inline]
pub const fn verb_set_pin_ctl(codec: u8, nid: u8, ctl: u8) -> u32 {
    verb_12(codec, nid, VERB_SET_PIN_CTL, ctl)
}

#[inline]
pub const fn verb_set_eapd(codec: u8, nid: u8) -> u32 {
    verb_12(codec, nid, VERB_SET_EAPD_BTL, EAPD_ENABLE)
}

#[inline]
pub const fn verb_set_digi_enable(codec: u8, nid: u8) -> u32 {
    verb_12(codec, nid, VERB_SET_DIGI_CONV1, DIGI_CONV_ENABLE)
}

#[inline]
pub const fn verb_set_conn_select(codec: u8, nid: u8, idx: u8) -> u32 {
    verb_12(codec, nid, VERB_SET_CONN_SELECT, idx)
}

/// Unmute and set gain (`0..=127`) on a widget's Output Amplifier (Left + Right).
#[inline]
pub const fn verb_set_amp_out(codec: u8, nid: u8, gain: u8) -> u32 {
    // Bit 15 = Set Output Amp, Bit 13 = Left, Bit 12 = Right, Bit 7 = 0 (unmute).
    let payload: u16 = 0xB000 | ((gain & 0x7F) as u16);
    verb_4(codec, nid, VERB_SET_AMP_GAIN_4, payload)
}

/// Unmute and set gain (`0..=127`) on a widget's Input Amplifier at connection `conn_idx` (L+R).
#[inline]
pub const fn verb_set_amp_in(codec: u8, nid: u8, conn_idx: u8, gain: u8) -> u32 {
    // Bit 14 = Set Input Amp, Bit 13 = Left, Bit 12 = Right, Bits 11:8 = index, Bit 7 = 0.
    let payload: u16 = 0x7000 | (((conn_idx & 0x0F) as u16) << 8) | ((gain & 0x7F) as u16);
    verb_4(codec, nid, VERB_SET_AMP_GAIN_4, payload)
}

/// Decode `PARAM_NODE_COUNT` response into `(start_nid, count)`.
#[inline]
pub const fn decode_node_count(resp: u32) -> (u8, u8) {
    (((resp >> 16) & 0xFF) as u8, (resp & 0xFF) as u8)
}

/// Extract widget type (`WTYPE_*`) from `PARAM_AW_CAP`.
#[inline]
pub const fn widget_type(aw_cap: u32) -> u8 {
    ((aw_cap >> 20) & 0x0F) as u8
}

/// True when `PARAM_AW_CAP` indicates a digital converter/pin widget.
#[inline]
pub const fn widget_is_digital(aw_cap: u32) -> bool {
    (aw_cap & (1 << 9)) != 0
}

/// Choose a safe 0 dB / usable output gain step from `PARAM_OUT_AMP_CAP`.
///
/// Uses the codec's advertised 0 dB offset (`bits 6:0`), clamped to `num_steps` (`bits 14:8`),
/// falling back to `num_steps` (or `0x7F` when caps read 0).
#[inline]
pub const fn safe_amp_gain(amp_cap: u32) -> u8 {
    let offset = (amp_cap & 0x7F) as u8;
    let num_steps = ((amp_cap >> 8) & 0x7F) as u8;
    if num_steps == 0 {
        if offset > 0 { offset } else { 0x7F }
    } else if offset > 0 && offset <= num_steps {
        offset
    } else {
        num_steps
    }
}

/// Score a Pin Complex widget as an output candidate (`Some(rank)` where lower is preferred, or
/// `None` if not a connected output pin).
///
/// Rejects pins without `PIN_CAP_OUT` or with `Port Connectivity == 1` (no physical connection).
/// Prefers analog Line-Out (`0`) -> Headphone (`1`) -> Speaker (`2`) -> HDMI/Digital Out (`3`) ->
/// SPDIF (`4`) -> other output pins (`5`).
#[inline]
pub const fn output_pin_rank(pin_cap: u32, cfg_def: u32) -> Option<(u8, u8)> {
    if (pin_cap & PIN_CAP_OUT) == 0 {
        return None;
    }
    let port_conn = ((cfg_def >> 30) & 0x03) as u8;
    if port_conn == 1 {
        return None; // No physical connection
    }
    let dev = ((cfg_def >> 20) & 0x0F) as u8;
    let rank = match dev {
        PIN_DEV_LINE_OUT => 0,
        PIN_DEV_HP_OUT => 1,
        PIN_DEV_SPEAKER => 2,
        PIN_DEV_DIG_OTHER_OUT => 3,
        PIN_DEV_SPDIF_OUT => 4,
        _ if (pin_cap & (PIN_CAP_HDMI | PIN_CAP_DP)) != 0 => {
            return Some((3, PIN_DEV_DIG_OTHER_OUT));
        }
        _ => return None,
    };
    Some((rank, dev))
}

/// Human-readable short name for a pin default device code (`PIN_DEV_*`).
#[inline]
pub const fn pin_dev_name(dev: u8) -> &'static str {
    match dev {
        PIN_DEV_LINE_OUT => "line-out",
        PIN_DEV_SPEAKER => "speaker",
        PIN_DEV_HP_OUT => "hp-out",
        PIN_DEV_SPDIF_OUT => "spdif",
        PIN_DEV_DIG_OTHER_OUT => "hdmi-dig",
        _ => "none",
    }
}

/// Compute `SD_CTL` register value for Output Stream 0 (`STRM = OUTPUT_STREAM_TAG`, interrupts
/// masked, optional `RUN` bit).
#[inline]
pub const fn output_sd_ctl(run: bool) -> u32 {
    ((OUTPUT_STREAM_TAG as u32) << SD_CTL_STRM_SHIFT) | if run { SD_CTL_RUN } else { 0 }
}

/// Compute buffered bytes ahead of hardware `lpib` in a cyclic `DMA_BYTES` buffer.
#[inline]
pub const fn cyclic_buffered(write_pos: usize, lpib: usize, buf_len: usize) -> usize {
    if buf_len == 0 {
        return 0;
    }
    let wp = write_pos % buf_len;
    let rp = lpib % buf_len;
    (wp + buf_len - rp) % buf_len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pci_class_and_probe_ranking() {
        assert!(is_hda_class(0x0403_0000));
        assert!(is_hda_class(0x0403_0001));
        assert!(!is_hda_class(0x0401_0000)); // AC97 multimedia audio
        assert!(!is_hda_class(0x0200_0005)); // Ethernet

        // Onboard Intel & AMD FCH analog controllers rank ahead of GPU HDMI audio.
        assert_eq!(controller_probe_rank(VENDOR_INTEL, 0x2668), 0);
        assert_eq!(controller_probe_rank(VENDOR_AMD, 0x15E3), 0);
        assert_eq!(controller_probe_rank(VENDOR_AMD, 0x1487), 0);
        assert!(controller_probe_rank(VENDOR_AMD, 0x15E3) < controller_probe_rank(0x1002, 0xAB28));
        assert!(
            controller_probe_rank(VENDOR_INTEL, 0x293E) < controller_probe_rank(0x10DE, 0x22BA)
        );
    }

    #[test]
    fn gcap_and_ring_size_decoding() {
        // QEMU intel-hda / ich9: ISS=4, OSS=4, BSS=0, 64OK=1 -> 0x4401.
        let g = decode_gcap(0x4401);
        assert_eq!(g.oss, 4);
        assert_eq!(g.iss, 4);
        assert_eq!(g.bss, 0);
        assert!(g.addr64);
        assert_eq!(output_stream_base(0x4401), Some(0x80 + 4 * 0x20));
        assert_eq!(output_stream_base(0x0401), None); // OSS == 0

        assert_eq!(select_ring_size(0x42), Some((0x02, 256)));
        assert_eq!(select_ring_size(0x21), Some((0x01, 16)));
        assert_eq!(select_ring_size(0x10), Some((0x00, 2)));
        assert_eq!(select_ring_size(0x00), None);
    }

    #[test]
    fn codec_verb_encodings() {
        assert_eq!(verb_get_param(0, 0x01, PARAM_NODE_COUNT), 0x001F_0004);
        assert_eq!(verb_set_power_d0(2, 0x02), 0x2027_0500);
        assert_eq!(verb_set_stream_chan(0, 0x02, 1, 0), 0x0027_0610);
        assert_eq!(
            verb_set_conv_fmt(0, 0x02, FMT_48KHZ_16BIT_STEREO),
            0x0022_0011
        );
        assert_eq!(verb_set_pin_ctl(0, 0x14, PIN_CTL_OUT_EN), 0x0147_0740);
        assert_eq!(verb_set_amp_out(0, 0x02, 0x40), 0x0023_B040);
        assert_eq!(verb_set_amp_in(0, 0x0C, 3, 0x20), 0x00C3_7320);
        assert_eq!(verb_set_eapd(0, 0x14), 0x0147_0C02);
        assert_eq!(verb_set_digi_enable(0, 0x03), 0x0037_0D01);
        assert_eq!(output_sd_ctl(true), (1 << 20) | SD_CTL_RUN);
        assert_eq!(output_sd_ctl(false), 1 << 20);
    }

    #[test]
    fn pin_ranking_gain_and_cyclic_ring() {
        // Unconnected pin (port_conn == 1) rejected even with PIN_CAP_OUT.
        let unconnected = (1u32 << 30) | ((PIN_DEV_LINE_OUT as u32) << 20);
        assert_eq!(output_pin_rank(PIN_CAP_OUT, unconnected), None);
        // Input-only pin rejected.
        let line_out = (PIN_DEV_LINE_OUT as u32) << 20;
        assert_eq!(output_pin_rank(0, line_out), None);
        // Line-Out > HP > Speaker > HDMI/Digital > SPDIF.
        let hp_out = (PIN_DEV_HP_OUT as u32) << 20;
        let spk_out = (2u32 << 30) | ((PIN_DEV_SPEAKER as u32) << 20);
        let hdmi_out = (PIN_DEV_DIG_OTHER_OUT as u32) << 20;
        let r_line = output_pin_rank(PIN_CAP_OUT, line_out).unwrap().0;
        let r_hp = output_pin_rank(PIN_CAP_OUT, hp_out).unwrap().0;
        let r_spk = output_pin_rank(PIN_CAP_OUT, spk_out).unwrap().0;
        let r_hdmi = output_pin_rank(PIN_CAP_OUT, hdmi_out).unwrap().0;
        assert!(r_line < r_hp && r_hp < r_spk && r_spk < r_hdmi);

        // Gain selection: 0 dB offset within num_steps, else num_steps, else 0x7F.
        assert_eq!(safe_amp_gain((64 << 8) | 64), 64);
        assert_eq!(safe_amp_gain((87 << 8) | 64), 64);
        assert_eq!(safe_amp_gain((40 << 8) | 0), 40);
        assert_eq!(safe_amp_gain(0), 0x7F);

        assert_eq!(cyclic_buffered(4096, 0, DMA_BYTES), 4096);
        assert_eq!(cyclic_buffered(1024, DMA_BYTES - 1024, DMA_BYTES), 2048);
    }

    #[test]
    fn hdmi_pin_sense_and_digital_detection() {
        assert_eq!(verb_get_pin_sense(0, 0x05), 0x005F_0900);
        assert!(pin_sense_presence(PIN_SENSE_PRESENCE));
        assert!(!pin_sense_presence(0));
        assert!(pin_sense_eld_valid(PIN_SENSE_ELD_VALID));
        assert!(!pin_sense_eld_valid(PIN_SENSE_PRESENCE));
        assert!(is_digital_pin(
            PIN_CAP_OUT | PIN_CAP_HDMI,
            PIN_DEV_DIG_OTHER_OUT
        ));
        assert!(is_digital_pin(PIN_CAP_OUT | PIN_CAP_DP, 0x0F));
        assert!(!is_digital_pin(PIN_CAP_OUT, PIN_DEV_LINE_OUT));
        // Pin with HDMI/DP capability bit accepted even if default dev code is non-standard.
        assert_eq!(
            output_pin_rank(PIN_CAP_OUT | PIN_CAP_HDMI, 0x0F << 20),
            Some((3, PIN_DEV_DIG_OTHER_OUT))
        );
    }
}
