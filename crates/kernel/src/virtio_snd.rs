//! Emulated `virtio-snd` audio device (`00:08.0`, Vendor `0x1AF4`, Device `0x1019`,
//! Subsystem `0x0019` = `VIRTIO_ID_SOUND`, Class `0x040100`, cards 33.0 & 33.1).
//!
//! Exposed as a transitional VirtIO 1.0 PCI device with both a BAR4 MMIO transport (providing
//! `VIRTIO_F_VERSION_1` required by Linux's `sound/virtio/virtio_card.c`) and a legacy BAR0 I/O
//! window at `SND_BASE = 0xC0E0`.
//!
//! Virtqueues (`SND_QUEUES = 4`):
//! - `0`: `control` — handles `JACK_INFO`, `PCM_INFO`, `CHMAP_INFO`, and full PCM state
//!   transitions (`SET_PARAMS`, `PREPARE`, `START`, `STOP`, `RELEASE`).
//! - `1`: `event`   — holds guest-posted async event buffers cleanly.
//! - `2`: `tx`      — drains playback S16_LE PCM I/O requests into a bounded 64 KiB per-domain
//!   ring buffer and returns `virtio_snd_pcm_status { status: VIRTIO_SND_S_OK, latency_bytes }`.
//! - `3`: `rx`      — initialized cleanly (unused; playback-only stream 0).

use crate::virtio::{GuestRam, Regs, next_chain};
use crate::virtqueue::SplitVirtqueue;
use alloc::boxed::Box;
use alloc::vec;
use virtio_modern::{self as vm, CommonCfg, Event};

/// Legacy I/O BAR0 base of `virtio-snd` (`0xC0E0..=0xC0FF`).
pub const SND_BASE: u16 = 0xC0E0;
/// Legacy virtual IRQ vector for `virtio-snd` (maps to `SND_GSI = 12` in Linux domains).
pub const SND_IRQ: u8 = 0x48;
/// Capacity of the per-domain bounded PCM ring buffer (64 KiB).
pub const SND_RING_CAP: usize = 65536;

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
const VIRTIO_SND_PCM_FMT_S16: u8 = 5;
const VIRTIO_SND_PCM_FMT_S16_MASK: u64 = 1 << 5;
const VIRTIO_SND_PCM_RATE_44100: u8 = 6;
const VIRTIO_SND_PCM_RATE_48000: u8 = 7;
const VIRTIO_SND_PCM_RATE_44100_MASK: u64 = 1 << 6;
const VIRTIO_SND_PCM_RATE_48000_MASK: u64 = 1 << 7;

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

#[inline]
fn rdtsc() -> u64 {
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Lifecycle state of PCM playback stream 0.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmState {
    Idle = 0,
    ParamsSet = 1,
    Prepared = 2,
    Running = 3,
    Stopped = 4,
}

/// Emulated `virtio-snd` device for one guest domain.
pub struct VirtioSnd {
    enabled: bool,
    cfg: CommonCfg<SND_QUEUES>,
    queues: [Option<SplitVirtqueue>; SND_QUEUES],
    isr: u8,
    legacy_regs: Regs<SND_QUEUES>,
    // PCM stream 0 state machine & negotiated format
    state: PcmState,
    buffer_bytes: u32,
    period_bytes: u32,
    rate_hz: u32,
    channels: u8,
    format: u8,
    // Bounded 64 KiB per-domain PCM ring buffer (heap-allocated on enable, freed on Domain drop)
    ring_buf: Option<Box<[u8]>>,
    ring_head: usize,
    ring_tail: usize,
    ring_len: usize,
    // Cumulative TX audio statistics (preserved across guest shutdown reset for dom0 inspection)
    total_tx_bytes: u64,
    total_tx_frames: u64,
    nonzero_samples: u64,
    // Minimum TSC pacing between consecutive TX period completions so Linux's `elapsed_period`
    // workqueue always observes each period before `hw_ptr` wraps modulo `buffer_bytes`.
    last_tx_tsc: u64,
}

impl VirtioSnd {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            cfg: CommonCfg::new(vm::VIRTIO_F_VERSION_1),
            queues: [const { None }; SND_QUEUES],
            isr: 0,
            legacy_regs: Regs::new(),
            state: PcmState::Idle,
            buffer_bytes: 0,
            period_bytes: 0,
            rate_hz: 0,
            channels: 0,
            format: 0,
            ring_buf: None,
            ring_head: 0,
            ring_tail: 0,
            ring_len: 0,
            total_tx_bytes: 0,
            total_tx_frames: 0,
            nonzero_samples: 0,
            last_tx_tsc: 0,
        }
    }

    /// Enable the `virtio-snd` device for this domain (`SND_ATTACH = 10`).
    pub fn enable(&mut self) {
        self.enabled = true;
        if self.ring_buf.is_none() {
            self.ring_buf = Some(vec![0u8; SND_RING_CAP].into_boxed_slice());
        }
    }

    /// True while an unacknowledged interrupt is pending (for IOAPIC unmask level re-assertion).
    pub fn isr_pending(&self) -> bool {
        self.enabled && (self.isr != 0 || self.legacy_regs.isr_status != 0)
    }

    /// True while stream 0 is actively playing (`PcmState::Running`).
    pub fn is_running(&self) -> bool {
        self.enabled && self.state == PcmState::Running
    }

    /// True when `virtio-snd` has been attached/enabled for this domain (`SND_ATTACH`).
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Negotiated period duration in host TSC ticks: `(period_frames * 1_000_000 / rate_hz)` us.
    /// Falls back to 15 ms if stream parameters have not been negotiated yet.
    fn period_gap_tsc(&self) -> u64 {
        let tsc_khz = crate::cpuid::tsc_khz() as u64;
        let frame_bytes = (self.channels.max(1) as u64) * 2;
        let period_frames = (self.period_bytes as u64) / frame_bytes;
        if period_frames > 0 && self.rate_hz > 0 {
            let period_us = period_frames.saturating_mul(1_000_000) / (self.rate_hz as u64);
            period_us.saturating_mul(tsc_khz) / 1000
        } else {
            tsc_khz.saturating_mul(15)
        }
    }

    /// Complete at most one queued TX period on a scheduler timer/HLT tick so ALSA's `hw_ptr`
    /// advances one period at a time without wrapping modulo `buffer_bytes` in a single IRQ.
    pub fn tick(&mut self, ram: &GuestRam, dom_id: u16, vcpu_id: u8) -> bool {
        if !self.enabled || self.state != PcmState::Running {
            return false;
        }
        let now = rdtsc();
        // Pace period completions to match the negotiated `period_bytes` duration
        // (`(period_frames * 1_000_000) / rate_hz` us) so Linux's `elapsed_period` workqueue
        // tracks real-time audio cadence without starving or wrapping `hw_ptr`.
        let min_gap = self.period_gap_tsc();
        let elapsed = now.saturating_sub(self.last_tx_tsc);
        if self.last_tx_tsc != 0 && elapsed < min_gap {
            return false;
        }
        // Catch up by at most 2 periods if a host/guest stall delayed ticks, preventing TX backlog
        // without wrapping ALSA's `hw_ptr` modulo `buffer_bytes`.
        let max_chains = if self.last_tx_tsc != 0 && elapsed >= min_gap.saturating_mul(2) {
            2
        } else {
            1
        };
        if let Some(mut txq) = self.queues[VQ_TX].take() {
            let d = self.service_tx(&mut txq, ram, max_chains, dom_id, vcpu_id);
            self.queues[VQ_TX] = Some(txq);
            if d {
                self.last_tx_tsc = now;
                self.isr |= 1;
                return true;
            }
        }
        if let Some(mut txq) = self.legacy_regs.queues[VQ_TX].take() {
            let d = self.service_tx(&mut txq, ram, max_chains, dom_id, vcpu_id);
            self.legacy_regs.queues[VQ_TX] = Some(txq);
            if d {
                self.last_tx_tsc = now;
                self.legacy_regs.isr_status |= 1;
                return true;
            }
        }
        false
    }

    /// Snapshot stream state and TX ring statistics for `dom0` (`SND_STATS = 11`).
    pub fn stats(&self) -> hv_abi::SndStats {
        hv_abi::SndStats {
            total_tx_bytes: self.total_tx_bytes,
            total_tx_frames: self.total_tx_frames,
            nonzero_samples: self.nonzero_samples,
            buffered_bytes: self.ring_len as u32,
            state: self.state as u32,
            rate_hz: self.rate_hz,
            channels: self.channels as u32,
        }
    }

    /// Drain up to `out.len()` bytes of buffered S16_LE PCM audio from the per-domain ring buffer
    /// (`SND_DRAIN = 12`). Returns the number of bytes copied.
    pub fn drain_pcm(&mut self, out: &mut [u8]) -> usize {
        let Some(buf) = self.ring_buf.as_deref() else {
            return 0;
        };
        let n = out.len().min(self.ring_len);
        if n == 0 {
            return 0;
        }
        let first = n.min(SND_RING_CAP - self.ring_head);
        out[..first].copy_from_slice(&buf[self.ring_head..self.ring_head + first]);
        if n > first {
            out[first..n].copy_from_slice(&buf[..n - first]);
        }
        self.ring_head = (self.ring_head + n) % SND_RING_CAP;
        self.ring_len -= n;
        n
    }

    /// Push PCM bytes into the ring buffer. Returns the number of bytes dropped due to overflow.
    fn push_pcm_bytes(&mut self, data: &[u8]) -> usize {
        if self.ring_buf.is_none() {
            self.ring_buf = Some(vec![0u8; SND_RING_CAP].into_boxed_slice());
        }
        let Some(buf) = self.ring_buf.as_deref_mut() else {
            return 0;
        };
        // If incoming slice is larger than the entire ring, keep only the newest `SND_RING_CAP` bytes.
        let src = if data.len() >= SND_RING_CAP {
            self.ring_head = 0;
            self.ring_tail = 0;
            self.ring_len = 0;
            &data[data.len() - SND_RING_CAP..]
        } else {
            data
        };
        let len = src.len();
        if len == 0 {
            return 0;
        }
        // Drop oldest bytes if ring would overflow.
        let mut dropped = 0usize;
        if self.ring_len + len > SND_RING_CAP {
            dropped = self.ring_len + len - SND_RING_CAP;
            self.ring_head = (self.ring_head + dropped) % SND_RING_CAP;
            self.ring_len -= dropped;
        }
        let first = len.min(SND_RING_CAP - self.ring_tail);
        buf[self.ring_tail..self.ring_tail + first].copy_from_slice(&src[..first]);
        if len > first {
            buf[..len - first].copy_from_slice(&src[first..]);
        }
        self.ring_tail = (self.ring_tail + len) % SND_RING_CAP;
        self.ring_len += len;
        dropped
    }

    fn reset(&mut self) {
        self.cfg.reset();
        self.isr = 0;
        self.queues = [const { None }; SND_QUEUES];
        self.legacy_regs.reset();
        self.state = PcmState::Idle;
        self.last_tx_tsc = 0;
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
    pub fn mmio_write(
        &mut self,
        off: u32,
        size: u8,
        val: u32,
        ram: &GuestRam,
        dom_id: u16,
        vcpu_id: u8,
    ) -> Option<u8> {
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
                    VQ_CONTROL => {
                        let mut d = if let Some(mut vq) = self.queues[VQ_CONTROL].take() {
                            let c = self.service_control(&mut vq, ram);
                            self.queues[VQ_CONTROL] = Some(vq);
                            c
                        } else {
                            false
                        };
                        if let Some(mut txq) = self.queues[VQ_TX].take() {
                            if self.state == PcmState::Running {
                                let tx_done = self.service_tx(&mut txq, ram, 1, dom_id, vcpu_id);
                                if tx_done {
                                    self.last_tx_tsc = rdtsc();
                                }
                                d |= tx_done;
                            } else {
                                // On PCM_STOP / PCM_RELEASE / PCM_PREPARE, immediately complete all
                                // in-flight TX buffers so Linux `virtsnd_pcm_sync_stop` never hangs.
                                d |= self.drain_pending_tx(&mut txq, ram);
                            }
                            self.queues[VQ_TX] = Some(txq);
                        }
                        d
                    }
                    VQ_TX => {
                        if self.state == PcmState::Running
                            && let Some(mut vq) = self.queues[VQ_TX].take()
                        {
                            let now = rdtsc();
                            let min_gap = self.period_gap_tsc();
                            let d = if self.last_tx_tsc == 0
                                || now.saturating_sub(self.last_tx_tsc) >= min_gap
                            {
                                let done = self.service_tx(&mut vq, ram, 1, dom_id, vcpu_id);
                                if done {
                                    self.last_tx_tsc = now;
                                }
                                done
                            } else {
                                false
                            };
                            self.queues[VQ_TX] = Some(vq);
                            d
                        } else {
                            false
                        }
                    }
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
        dom_id: u16,
        vcpu_id: u8,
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
                    VQ_CONTROL => {
                        let mut d = if let Some(mut vq) = self.legacy_regs.queues[VQ_CONTROL].take()
                        {
                            let c = self.service_control(&mut vq, ram);
                            self.legacy_regs.queues[VQ_CONTROL] = Some(vq);
                            c
                        } else {
                            false
                        };
                        if let Some(mut txq) = self.legacy_regs.queues[VQ_TX].take() {
                            if self.state == PcmState::Running {
                                d |= self.service_tx(&mut txq, ram, 1, dom_id, vcpu_id);
                            } else {
                                d |= self.drain_pending_tx(&mut txq, ram);
                            }
                            self.legacy_regs.queues[VQ_TX] = Some(txq);
                        }
                        d
                    }
                    VQ_TX => {
                        if self.state == PcmState::Running
                            && let Some(mut vq) = self.legacy_regs.queues[VQ_TX].take()
                        {
                            let d = self.service_tx(&mut vq, ram, 1, dom_id, vcpu_id);
                            self.legacy_regs.queues[VQ_TX] = Some(vq);
                            d
                        } else {
                            false
                        }
                    }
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

    /// Drain up to 64 pending requests on `queue 0` (`control`).
    fn service_control(&mut self, vq: &mut SplitVirtqueue, ram: &GuestRam) -> bool {
        let mut done = false;
        let mut processed = 0usize;
        while processed < 64
            && let Some(chain) = next_chain(vq, ram)
        {
            processed += 1;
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
            let resp_len = self.build_control_resp(&req[..req_len], &mut resp);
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

    /// Build the response bytes for one `control` virtqueue request and update PCM stream state.
    fn build_control_resp(&mut self, req: &[u8], resp: &mut [u8; 64]) -> usize {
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
                resp[4..8].copy_from_slice(&0u32.to_le_bytes());
                resp[8..12].copy_from_slice(&0u32.to_le_bytes());
                resp[12..20].copy_from_slice(&VIRTIO_SND_PCM_FMT_S16_MASK.to_le_bytes());
                resp[20..28].copy_from_slice(
                    &(VIRTIO_SND_PCM_RATE_44100_MASK | VIRTIO_SND_PCM_RATE_48000_MASK)
                        .to_le_bytes(),
                );
                resp[28] = VIRTIO_SND_D_OUTPUT;
                resp[29] = 1;
                resp[30] = 2;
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
                resp[4..8].copy_from_slice(&0u32.to_le_bytes());
                resp[8] = VIRTIO_SND_D_OUTPUT;
                resp[9] = 2;
                resp[10] = VIRTIO_SND_CHMAP_FL;
                resp[11] = VIRTIO_SND_CHMAP_FR;
                4 + (size as usize).min(24)
            }
            VIRTIO_SND_R_PCM_SET_PARAMS => {
                // struct virtio_snd_pcm_set_params (24 bytes):
                // [0..4] code, [4..8] stream_id, [8..12] buffer_bytes, [12..16] period_bytes,
                // [16..20] features, [20] channels, [21] format, [22] rate, [23] padding
                if req.len() < 24 {
                    resp[0..4].copy_from_slice(&VIRTIO_SND_S_BAD_MSG.to_le_bytes());
                    return 4;
                }
                let stream_id = u32::from_le_bytes([req[4], req[5], req[6], req[7]]);
                let buffer_bytes = u32::from_le_bytes([req[8], req[9], req[10], req[11]]);
                let period_bytes = u32::from_le_bytes([req[12], req[13], req[14], req[15]]);
                let channels = req[20];
                let format = req[21];
                let rate = req[22];
                let rate_hz = match rate {
                    VIRTIO_SND_PCM_RATE_44100 => 44100,
                    VIRTIO_SND_PCM_RATE_48000 => 48000,
                    _ => 0,
                };
                if stream_id != 0
                    || buffer_bytes == 0
                    || period_bytes == 0
                    || period_bytes > buffer_bytes
                    || !(1..=2).contains(&channels)
                    || format != VIRTIO_SND_PCM_FMT_S16
                    || rate_hz == 0
                {
                    resp[0..4].copy_from_slice(&VIRTIO_SND_S_NOT_SUPP.to_le_bytes());
                    return 4;
                }
                self.buffer_bytes = buffer_bytes;
                self.period_bytes = period_bytes;
                self.channels = channels;
                self.format = format;
                self.rate_hz = rate_hz;
                self.state = PcmState::ParamsSet;
                resp[0..4].copy_from_slice(&VIRTIO_SND_S_OK.to_le_bytes());
                4
            }
            VIRTIO_SND_R_PCM_PREPARE => {
                let status = self.handle_pcm_ctrl(req, PcmState::Prepared);
                resp[0..4].copy_from_slice(&status.to_le_bytes());
                4
            }
            VIRTIO_SND_R_PCM_START => {
                let status = self.handle_pcm_ctrl(req, PcmState::Running);
                resp[0..4].copy_from_slice(&status.to_le_bytes());
                4
            }
            VIRTIO_SND_R_PCM_STOP => {
                let status = self.handle_pcm_ctrl(req, PcmState::Stopped);
                resp[0..4].copy_from_slice(&status.to_le_bytes());
                4
            }
            VIRTIO_SND_R_PCM_RELEASE => {
                let status = self.handle_pcm_ctrl(req, PcmState::Idle);
                resp[0..4].copy_from_slice(&status.to_le_bytes());
                4
            }
            _ => {
                resp[0..4].copy_from_slice(&VIRTIO_SND_S_NOT_SUPP.to_le_bytes());
                4
            }
        }
    }

    fn handle_pcm_ctrl(&mut self, req: &[u8], target: PcmState) -> u32 {
        if req.len() < 8 {
            return VIRTIO_SND_S_BAD_MSG;
        }
        let stream_id = u32::from_le_bytes([req[4], req[5], req[6], req[7]]);
        if stream_id != 0 {
            return VIRTIO_SND_S_BAD_MSG;
        }
        let ok = match target {
            PcmState::Prepared => {
                self.rate_hz != 0
                    && matches!(
                        self.state,
                        PcmState::ParamsSet
                            | PcmState::Prepared
                            | PcmState::Stopped
                            | PcmState::Idle
                    )
            }
            PcmState::Running => matches!(
                self.state,
                PcmState::Prepared | PcmState::Stopped | PcmState::Running
            ),
            PcmState::Stopped => matches!(
                self.state,
                PcmState::Running | PcmState::Prepared | PcmState::Stopped | PcmState::Idle
            ),
            PcmState::Idle => true,
            PcmState::ParamsSet => false,
        };
        if !ok {
            return VIRTIO_SND_S_BAD_MSG;
        }
        self.state = target;
        if matches!(target, PcmState::Stopped | PcmState::Idle) {
            self.last_tx_tsc = 0;
            self.ring_head = 0;
            self.ring_tail = 0;
            self.ring_len = 0;
        }
        VIRTIO_SND_S_OK
    }

    /// Immediately complete all in-flight TX buffers on `queue 2` (`tx`) without copying stale
    /// audio, bounded to 256 chains so a stopped/released stream never hangs Linux's
    /// `virtsnd_pcm_sync_stop()` wait loop.
    fn drain_pending_tx(&mut self, vq: &mut SplitVirtqueue, ram: &GuestRam) -> bool {
        let mut done = false;
        let mut processed = 0usize;
        let mut status = [0u8; 8];
        status[0..4].copy_from_slice(&VIRTIO_SND_S_OK.to_le_bytes());
        while processed < 256
            && let Some(chain) = next_chain(vq, ram)
        {
            processed += 1;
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

    /// Drain up to `max_chains` pending playback buffers on `queue 2` (`tx`), strip the 4-byte
    /// `virtio_snd_pcm_xfer` header, copy raw S16_LE samples into the bounded 64 KiB ring buffer,
    /// and write back `virtio_snd_pcm_status { status: VIRTIO_SND_S_OK, latency_bytes }`.
    fn service_tx(
        &mut self,
        vq: &mut SplitVirtqueue,
        ram: &GuestRam,
        max_chains: usize,
        dom_id: u16,
        vcpu_id: u8,
    ) -> bool {
        let mut done = false;
        let mut processed = 0usize;
        let mut tmp = [0u8; 1024];
        while processed < max_chains
            && let Some(chain) = next_chain(vq, ram)
        {
            processed += 1;
            let mut hdr = [0u8; 4];
            let mut hdr_got = 0usize;
            let mut payload_bytes = 0u64;
            let mut dropped_bytes = 0u64;
            let mut carry: Option<u8> = None;

            for &(addr, len, writable) in &chain.segs {
                if writable {
                    continue;
                }
                let mut seg_off = 0usize;
                let seg_len = len as usize;
                while seg_off < seg_len {
                    if hdr_got < hdr.len() {
                        let need = (hdr.len() - hdr_got).min(seg_len - seg_off);
                        if ram
                            .read(addr + seg_off as u64, &mut hdr[hdr_got..hdr_got + need])
                            .is_none()
                        {
                            break;
                        }
                        hdr_got += need;
                        seg_off += need;
                        continue;
                    }
                    let chunk = (seg_len - seg_off).min(tmp.len());
                    if ram.read(addr + seg_off as u64, &mut tmp[..chunk]).is_none() {
                        break;
                    }
                    let slice = &tmp[..chunk];
                    dropped_bytes += self.push_pcm_bytes(slice) as u64;
                    payload_bytes += chunk as u64;

                    // Count non-zero S16_LE samples, preserving odd-byte alignment across chunks.
                    let mut idx = 0usize;
                    if let Some(prev) = carry.take() {
                        let s = i16::from_le_bytes([prev, slice[0]]);
                        if s != 0 {
                            self.nonzero_samples += 1;
                        }
                        idx = 1;
                    }
                    while idx + 1 < slice.len() {
                        let s = i16::from_le_bytes([slice[idx], slice[idx + 1]]);
                        if s != 0 {
                            self.nonzero_samples += 1;
                        }
                        idx += 2;
                    }
                    if idx < slice.len() {
                        carry = Some(slice[idx]);
                    }
                    seg_off += chunk;
                }
            }

            let stream_id = u32::from_le_bytes(hdr);
            let status_code = if hdr_got == 4 && stream_id == 0 {
                let frame_bytes = (self.channels.max(1) as u64) * 2;
                self.total_tx_bytes += payload_bytes;
                self.total_tx_frames += payload_bytes / frame_bytes;
                // Record virtio-snd TX for flight recorder (card 36.0).
                crate::trace::record_virtio_snd_tx(
                    dom_id,
                    vcpu_id,
                    payload_bytes as u32,
                    (payload_bytes / frame_bytes) as u32,
                );
                // Record dropped bytes as a separate trace event for observability.
                if dropped_bytes > 0 {
                    crate::trace::record_virtio_snd_tx(
                        dom_id,
                        vcpu_id,
                        dropped_bytes as u32,
                        (dropped_bytes / frame_bytes) as u32,
                    );
                }
                VIRTIO_SND_S_OK
            } else {
                VIRTIO_SND_S_BAD_MSG
            };

            let mut status = [0u8; 8];
            status[0..4].copy_from_slice(&status_code.to_le_bytes());
            status[4..8].copy_from_slice(&(self.ring_len as u32).to_le_bytes());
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
