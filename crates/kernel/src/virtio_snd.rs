//! Emulated `virtio-snd` audio device (`00:08.0`, Vendor `0x1AF4`, Device `0x1019`,
//! Subsystem `0x0019` = `VIRTIO_ID_SOUND`, Class `0x040100`, card 33.0).
//!
//! Exposed as a transitional VirtIO 1.0 PCI device with both a BAR4 MMIO transport (providing
//! `VIRTIO_F_VERSION_1` required by Linux's `sound/virtio/virtio_card.c`) and a legacy BAR0 I/O
//! window at `SND_BASE = 0xC0E0`.
//!
//! Virtqueues (`SND_QUEUES = 4`):
//! - `0`: `control` — handles `JACK_INFO`, `PCM_INFO`, `CHMAP_INFO`, and PCM lifecycle stubs.
//! - `1`: `event`   — holds guest-posted async event buffers cleanly.
//! - `2`: `tx`      — drains playback PCM I/O requests with `VIRTIO_SND_S_OK` status.
//! - `3`: `rx`      — initialized cleanly (unused; playback-only stream 0).

use crate::virtio::{GuestRam, Regs, next_chain};
use crate::virtqueue::SplitVirtqueue;
use virtio_modern::{self as vm, CommonCfg, Event};

/// Legacy I/O BAR0 base of `virtio-snd` (`0xC0E0..=0xC0FF`).
pub const SND_BASE: u16 = 0xC0E0;
/// Legacy virtual IRQ vector for `virtio-snd` (maps to `SND_GSI = 12` in Linux domains).
pub const SND_IRQ: u8 = 0x48;

/// Number of virtqueues required by upstream Linux `virtsnd_find_vqs` (`VIRTIO_SND_VQ_MAX = 4`).
pub const SND_QUEUES: usize = 4;
const VQ_CONTROL: usize = 0;
const VQ_EVENT: usize = 1;
const VQ_TX: usize = 2;

/// VirtIO-Sound control request codes (`include/uapi/linux/virtio_snd.h`).
const VIRTIO_SND_R_JACK_INFO: u32 = 1;
const VIRTIO_SND_R_PCM_INFO: u32 = 0x0100;
const VIRTIO_SND_R_PCM_SET_PARAMS: u32 = 0x0101;
const VIRTIO_SND_R_PCM_PREPARE: u32 = 0x0102;
const VIRTIO_SND_R_PCM_RELEASE: u32 = 0x0103;
const VIRTIO_SND_R_PCM_START: u32 = 0x0104;
const VIRTIO_SND_R_PCM_STOP: u32 = 0x0105;
const VIRTIO_SND_R_CHMAP_INFO: u32 = 0x0200;

/// VirtIO-Sound status codes.
const VIRTIO_SND_S_OK: u32 = 0x8000;
const VIRTIO_SND_S_BAD_MSG: u32 = 0x8001;
const VIRTIO_SND_S_NOT_SUPP: u32 = 0x8002;

/// VirtIO-Sound PCM stream constants.
const VIRTIO_SND_D_OUTPUT: u8 = 0;
const VIRTIO_SND_PCM_FMT_S16: u64 = 1 << 5;
const VIRTIO_SND_PCM_RATE_44100: u64 = 1 << 6;
const VIRTIO_SND_PCM_RATE_48000: u64 = 1 << 7;

/// VirtIO-Sound standard stereo channel positions.
const VIRTIO_SND_CHMAP_FL: u8 = 3;
const VIRTIO_SND_CHMAP_FR: u8 = 4;

/// Static device configuration space (`struct virtio_snd_config`: jacks=1, streams=1, chmaps=1, controls=0).
const SND_CFG: [u8; 16] = [
    1, 0, 0, 0, // jacks = 1
    1, 0, 0, 0, // streams = 1
    1, 0, 0, 0, // chmaps = 1
    0, 0, 0, 0, // controls = 0
];

/// Emulated `virtio-snd` device for one guest domain.
pub struct VirtioSnd {
    enabled: bool,
    cfg: CommonCfg<SND_QUEUES>,
    queues: [Option<SplitVirtqueue>; SND_QUEUES],
    isr: u8,
    legacy_regs: Regs<SND_QUEUES>,
}

impl VirtioSnd {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            cfg: CommonCfg::new(vm::VIRTIO_F_VERSION_1),
            queues: [const { None }; SND_QUEUES],
            isr: 0,
            legacy_regs: Regs::new(),
        }
    }

    /// Enable the `virtio-snd` device for this domain (`SND_ATTACH = 10`).
    pub fn enable(&mut self) {
        self.enabled = true;
    }

    /// True while an unacknowledged interrupt is pending (for IOAPIC unmask level re-assertion).
    pub fn isr_pending(&self) -> bool {
        self.enabled && (self.isr != 0 || self.legacy_regs.isr_status != 0)
    }

    fn reset(&mut self) {
        self.cfg.reset();
        self.isr = 0;
        self.queues = [const { None }; SND_QUEUES];
        self.legacy_regs.reset();
    }

    /// Modern BAR4 MMIO read (`size` bytes at BAR offset `off`).
    pub fn mmio_read(&mut self, off: u32, size: u8) -> u32 {
        if !self.enabled {
            return 0xFFFF_FFFF;
        }
        let mut out = 0u32;
        match off {
            vm::COMMON_OFF..=0x0FFF => out = self.cfg.read(off - vm::COMMON_OFF, size),
            vm::ISR_OFF..=0x1FFF => {
                if off == vm::ISR_OFF {
                    out = self.isr as u32;
                    self.isr = 0;
                }
            }
            vm::DEVICE_OFF..=0x2FFF => {
                for i in 0..size.min(4) as u32 {
                    let b = SND_CFG
                        .get((off - vm::DEVICE_OFF + i) as usize)
                        .copied()
                        .unwrap_or(0);
                    out |= (b as u32) << (8 * i);
                }
            }
            _ => {}
        }
        out
    }

    /// Modern BAR4 MMIO write (`size` bytes at BAR offset `off`). Returns `Some(SND_IRQ)` when a
    /// virtqueue completed work.
    pub fn mmio_write(&mut self, off: u32, size: u8, val: u32, ram: &GuestRam) -> Option<u8> {
        if !self.enabled {
            return None;
        }
        match off {
            vm::COMMON_OFF..=0x0FFF => {
                match self.cfg.write(off - vm::COMMON_OFF, size, val) {
                    Event::None => {}
                    Event::Reset => self.reset(),
                    Event::QueueEnable(q) => {
                        if let Some(c) = self.cfg.queues.get(q as usize).copied() {
                            match SplitVirtqueue::new_modern(c.size, c.desc, c.avail, c.used, ram) {
                                Some(vq) => self.queues[q as usize] = Some(vq),
                                None => self.cfg.clear_enable(q),
                            }
                        }
                    }
                }
                None
            }
            vm::NOTIFY_OFF..=0x3FFF => {
                let q = ((off - vm::NOTIFY_OFF) / vm::NOTIFY_MULT) as usize;
                let done = match q {
                    VQ_CONTROL => self.queues[VQ_CONTROL]
                        .as_mut()
                        .is_some_and(|vq| Self::service_control(vq, ram)),
                    VQ_TX => self.queues[VQ_TX]
                        .as_mut()
                        .is_some_and(|vq| Self::service_tx(vq, ram)),
                    VQ_EVENT | _ => false,
                };
                if done {
                    self.isr |= 1;
                    Some(SND_IRQ)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Legacy BAR0 I/O read/write at offset `off` from `SND_BASE` (`0xC0E0`).
    pub fn handle_io(
        &mut self,
        off: u16,
        size: u8,
        is_in: bool,
        val: u32,
        ram: &GuestRam,
    ) -> (u32, Option<u8>) {
        if !self.enabled {
            return (if is_in { 0xFFFF_FFFF } else { 0 }, None);
        }
        if is_in {
            return (self.legacy_regs.read(off, size, &SND_CFG), None);
        }
        match self.legacy_regs.write(off, val, ram) {
            Some(q) => {
                let done = match q as usize {
                    VQ_CONTROL => self.legacy_regs.queues[VQ_CONTROL]
                        .as_mut()
                        .is_some_and(|vq| Self::service_control(vq, ram)),
                    VQ_TX => self.legacy_regs.queues[VQ_TX]
                        .as_mut()
                        .is_some_and(|vq| Self::service_tx(vq, ram)),
                    _ => false,
                };
                if done {
                    self.legacy_regs.isr_status |= 1;
                    (0, Some(SND_IRQ))
                } else {
                    (0, None)
                }
            }
            None => (0, None),
        }
    }

    /// Drain all pending requests on `queue 0` (`control`).
    fn service_control(vq: &mut SplitVirtqueue, ram: &GuestRam) -> bool {
        let mut done = false;
        while let Some(chain) = next_chain(vq, ram) {
            let mut req = [0u8; 64];
            let mut req_len = 0usize;
            for &(addr, len, writable) in &chain.segs {
                if writable {
                    continue;
                }
                let take = (len as usize).min(req.len() - req_len);
                if take > 0 && ram.read(addr, &mut req[req_len..req_len + take]).is_some() {
                    req_len += take;
                }
            }
            let mut resp = [0u8; 64];
            let resp_len = Self::build_control_resp(&req[..req_len], &mut resp);
            let mut written = 0usize;
            for &(addr, len, writable) in &chain.segs {
                if !writable || written >= resp_len {
                    continue;
                }
                let put = (len as usize).min(resp_len - written);
                if put > 0 && ram.write(addr, &resp[written..written + put]).is_some() {
                    written += put;
                }
            }
            if vq.push_used(ram, chain.head, written as u32).is_some() {
                done = true;
            }
        }
        done
    }

    /// Build the response bytes for one `control` virtqueue request.
    fn build_control_resp(req: &[u8], resp: &mut [u8; 64]) -> usize {
        if req.len() < 4 {
            resp[0..4].copy_from_slice(&VIRTIO_SND_S_BAD_MSG.to_le_bytes());
            return 4;
        }
        let code = u32::from_le_bytes([req[0], req[1], req[2], req[3]]);
        match code {
            VIRTIO_SND_R_JACK_INFO => {
                if req.len() < 16 {
                    resp[0..4].copy_from_slice(&VIRTIO_SND_S_BAD_MSG.to_le_bytes());
                    return 4;
                }
                let start_id = u32::from_le_bytes([req[4], req[5], req[6], req[7]]);
                let count = u32::from_le_bytes([req[8], req[9], req[10], req[11]]);
                let size = u32::from_le_bytes([req[12], req[13], req[14], req[15]]);
                if start_id != 0 || count != 1 || size < 24 {
                    resp[0..4].copy_from_slice(&VIRTIO_SND_S_BAD_MSG.to_le_bytes());
                    return 4;
                }
                resp[0..4].copy_from_slice(&VIRTIO_SND_S_OK.to_le_bytes());
                // struct virtio_snd_jack_info (24 bytes):
                // hda_fn_nid = 0, features = 0, defconf = rear green line-out, caps = output, connected = 1
                resp[4..8].copy_from_slice(&0u32.to_le_bytes());
                resp[8..12].copy_from_slice(&0u32.to_le_bytes());
                resp[12..16].copy_from_slice(&0x0101_4010u32.to_le_bytes());
                resp[16..20].copy_from_slice(&0x0000_0010u32.to_le_bytes());
                resp[20] = 1;
                4 + (size as usize).min(24)
            }
            VIRTIO_SND_R_PCM_INFO => {
                if req.len() < 16 {
                    resp[0..4].copy_from_slice(&VIRTIO_SND_S_BAD_MSG.to_le_bytes());
                    return 4;
                }
                let start_id = u32::from_le_bytes([req[4], req[5], req[6], req[7]]);
                let count = u32::from_le_bytes([req[8], req[9], req[10], req[11]]);
                let size = u32::from_le_bytes([req[12], req[13], req[14], req[15]]);
                if start_id != 0 || count != 1 || size < 32 {
                    resp[0..4].copy_from_slice(&VIRTIO_SND_S_BAD_MSG.to_le_bytes());
                    return 4;
                }
                resp[0..4].copy_from_slice(&VIRTIO_SND_S_OK.to_le_bytes());
                // struct virtio_snd_pcm_info (32 bytes):
                // stream 0: playback (OUTPUT), S16_LE, 44.1 kHz / 48 kHz, 1..=2 channels.
                resp[4..8].copy_from_slice(&0u32.to_le_bytes()); // hda_fn_nid
                resp[8..12].copy_from_slice(&0u32.to_le_bytes()); // features
                resp[12..20].copy_from_slice(&VIRTIO_SND_PCM_FMT_S16.to_le_bytes());
                resp[20..28].copy_from_slice(
                    &(VIRTIO_SND_PCM_RATE_44100 | VIRTIO_SND_PCM_RATE_48000).to_le_bytes(),
                );
                resp[28] = VIRTIO_SND_D_OUTPUT;
                resp[29] = 1; // channels_min
                resp[30] = 2; // channels_max
                4 + (size as usize).min(32)
            }
            VIRTIO_SND_R_CHMAP_INFO => {
                if req.len() < 16 {
                    resp[0..4].copy_from_slice(&VIRTIO_SND_S_BAD_MSG.to_le_bytes());
                    return 4;
                }
                let start_id = u32::from_le_bytes([req[4], req[5], req[6], req[7]]);
                let count = u32::from_le_bytes([req[8], req[9], req[10], req[11]]);
                let size = u32::from_le_bytes([req[12], req[13], req[14], req[15]]);
                if start_id != 0 || count != 1 || size < 24 {
                    resp[0..4].copy_from_slice(&VIRTIO_SND_S_BAD_MSG.to_le_bytes());
                    return 4;
                }
                resp[0..4].copy_from_slice(&VIRTIO_SND_S_OK.to_le_bytes());
                // struct virtio_snd_chmap_info (24 bytes):
                // hda_fn_nid = 0, direction = OUTPUT, channels = 2, positions = [FL, FR, ...].
                resp[4..8].copy_from_slice(&0u32.to_le_bytes());
                resp[8] = VIRTIO_SND_D_OUTPUT;
                resp[9] = 2;
                resp[10] = VIRTIO_SND_CHMAP_FL;
                resp[11] = VIRTIO_SND_CHMAP_FR;
                4 + (size as usize).min(24)
            }
            VIRTIO_SND_R_PCM_SET_PARAMS
            | VIRTIO_SND_R_PCM_PREPARE
            | VIRTIO_SND_R_PCM_RELEASE
            | VIRTIO_SND_R_PCM_START
            | VIRTIO_SND_R_PCM_STOP => {
                resp[0..4].copy_from_slice(&VIRTIO_SND_S_OK.to_le_bytes());
                4
            }
            _ => {
                resp[0..4].copy_from_slice(&VIRTIO_SND_S_NOT_SUPP.to_le_bytes());
                4
            }
        }
    }

    /// Drain pending playback buffers on `queue 2` (`tx`) with `VIRTIO_SND_S_OK`.
    fn service_tx(vq: &mut SplitVirtqueue, ram: &GuestRam) -> bool {
        let mut done = false;
        let mut status = [0u8; 8];
        status[0..4].copy_from_slice(&VIRTIO_SND_S_OK.to_le_bytes());
        while let Some(chain) = next_chain(vq, ram) {
            let mut written = 0usize;
            for &(addr, len, writable) in &chain.segs {
                if !writable || written >= status.len() {
                    continue;
                }
                let put = (len as usize).min(status.len() - written);
                if put > 0 && ram.write(addr, &status[written..written + put]).is_some() {
                    written += put;
                }
            }
            if vq.push_used(ram, chain.head, written as u32).is_some() {
                done = true;
            }
        }
        done
    }
}
