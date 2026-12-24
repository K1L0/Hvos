//! Bare-metal polling Intel/AMD High Definition Audio (HDA, PCI class `0x040300`) output driver.
//!
//! Pure register/verb/scoring logic lives in `virtio_modern::hda` (host unit-tested). This
//! module scans host PCIe ECAM for all class `0x040300` controllers, maps BAR0 MMIO uncached via
//! HHDM, disables all controller/stream interrupts (`INTCTL = 0` + PCI `INTX_DISABLE`), resets the
//! controller (`GCTL.CRST`), brings up `CORB`/`RIRB`, walks discovered codecs to configure analog
//! (or HDMI fallback) DAC -> [Mixer/Selector] -> Output Pin routes at `48 kHz 16-bit stereo`
//! (`0x0011`), and feeds Output Stream 0 via a cyclic 32-entry BDL + `64 KiB` DMA buffer.
//!
//! All DMA pages (18 x 4 KiB = 72 KiB) are allocated once at boot and retained for the life of
//! the hypervisor (or freed cleanly on probe failure) so runtime audio never alters `mem: free=`.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, Ordering, fence};

use hv_abi::boot_policy::{HdaSelectPlan, resolve_hda_select};
use hv_abi::{HOST_AUDIO_PCI_MAX, HostAudioPciDev};
use virtio_modern::hda::{
    BDL_ENTRIES, BdlEntry, CORBCTL_RUN, CORBRP_RST, DMA_BYTES, FMT_48KHZ_16BIT_STEREO,
    FN_GROUP_AUDIO, GCTL_CRST, OUTPUT_STREAM_TAG, PARAM_AW_CAP, PARAM_CONN_LIST_LEN,
    PARAM_FN_GROUP_TYPE, PARAM_NODE_COUNT, PARAM_OUT_AMP_CAP, PARAM_PIN_CAP, PARAM_VENDOR_ID,
    PIN_CAP_EAPD, PIN_CAP_HP, PIN_CTL_HP_EN, PIN_CTL_OUT_EN, PREROLL_BYTES, REG_CORBCTL,
    REG_CORBLBASE, REG_CORBRP, REG_CORBSIZE, REG_CORBSTS, REG_CORBUBASE, REG_CORBWP, REG_DPLBASE,
    REG_DPUBASE, REG_GCAP, REG_GCTL, REG_INTCTL, REG_RINTCNT, REG_RIRBCTL, REG_RIRBLBASE,
    REG_RIRBSIZE, REG_RIRBSTS, REG_RIRBUBASE, REG_RIRBWP, REG_SSYNC, REG_STATESTS, REG_WAKEEN,
    RIRBCTL_DMAEN, RIRBSTS_CLEAR, RIRBWP_RST, RirbEntry, SD_BDPL, SD_BDPU, SD_CBL, SD_CTL,
    SD_CTL_RUN, SD_CTL_SRST, SD_FMT, SD_LPIB, SD_LVI, SD_STS, SD_STS_CLEAR, SILENCE_GUARD_BYTES,
    SLOT_BYTES, VERB_GET_CONFIG_DEFAULT, VERB_GET_CONN_LIST, WTYPE_AUDIO_MIX, WTYPE_AUDIO_OUT,
    WTYPE_AUDIO_SEL, WTYPE_PIN_COMPLEX, controller_probe_rank, cyclic_buffered, decode_gcap,
    decode_node_count, is_digital_pin, is_hda_class, output_pin_rank, output_sd_ctl,
    output_stream_base, pin_dev_name, pin_sense_eld_valid, pin_sense_presence, safe_amp_gain,
    select_ring_size, verb_12, verb_get_param, verb_get_pin_sense, verb_set_amp_in,
    verb_set_amp_out, verb_set_conn_select, verb_set_conv_fmt, verb_set_digi_enable, verb_set_eapd,
    verb_set_pin_ctl, verb_set_power_d0, verb_set_stream_chan, widget_is_digital, widget_type,
};
use virtio_modern::r8125::decode_bar;

use crate::smp::IrqSpinLock;

const PAGE: usize = 4096;
const DMA_PAGES: usize = DMA_BYTES / PAGE; // 16 pages = 64 KiB
const CORB_OFFSET: usize = 0;
const RIRB_OFFSET: usize = 2048;

const RESET_TIMEOUT_MS: u64 = 20;
const STATESTS_TIMEOUT_MS: u64 = 10;
const RING_TIMEOUT_MS: u64 = 5;
const VERB_TIMEOUT_MS: u64 = 5;

const MAX_WIDGETS: usize = 64;
const MAX_CONNS: usize = 16;

/// Snapshot of the active HDA controller, codec route, and live DMA state.
#[derive(Clone, Copy, Debug, Default)]
pub struct HdaInfo {
    pub pci: HostAudioPciDev,
    pub codec_addr: u8,
    pub codec_id: u32,
    pub dac_nid: u8,
    pub pin_nid: u8,
    pub pin_dev: u8,
    pub routes: u8,
    pub running: bool,
    pub lpib: u32,
    pub corb_err: u64,
}

#[derive(Clone, Copy, Default)]
struct WidgetInfo {
    nid: u8,
    wtype: u8,
    aw_cap: u32,
    pin_cap: u32,
    cfg_def: u32,
    out_amp_cap: u32,
    conns: [u8; MAX_CONNS],
    conn_len: usize,
}

#[derive(Clone, Copy)]
struct OutputRoute {
    rank: u8,
    pin_nid: u8,
    pin_dev: u8,
    pin_cap: u32,
    pin_conn_idx: u8,
    pin_conn_len: usize,
    pin_digital: bool,
    pin_pres: bool,
    pin_eld: bool,
    mid_nid: Option<u8>,
    mid_wtype: u8,
    mid_conn_idx: u8,
    mid_out_amp: u32,
    dac_nid: u8,
    dac_aw_cap: u32,
    dac_out_amp: u32,
}

pub struct HdaHw {
    bar_va: usize,
    sd_base: usize,
    pci: HostAudioPciDev,
    codec_addr: u8,
    codec_id: u32,
    dac_nid: u8,
    pin_nid: u8,
    pin_dev: u8,
    routes: u8,
    #[allow(dead_code)]
    corb_rirb_pa: u64,
    bdl_va: *mut BdlEntry,
    bdl_pa: u64,
    dma_va: *mut u8,
    dma_pa: u64,
    write_pos: usize,
    running: bool,
    preroll_bytes: usize,
    pub active_dom: u32,
}

// SAFETY: `HdaHw` owns its DMA pages for the life of the hypervisor and is only accessed while
// holding `host_audio::HOST_AUDIO`'s `IrqSpinLock`.
unsafe impl Send for HdaHw {}

static PCI_HDA_DEVS: IrqSpinLock<([HostAudioPciDev; HOST_AUDIO_PCI_MAX], usize)> =
    IrqSpinLock::new((
        [HostAudioPciDev {
            bar0: 0,
            vendor: 0,
            device: 0,
            bus: 0,
            dev: 0,
            func: 0,
            rev: 0,
        }; HOST_AUDIO_PCI_MAX],
        0,
    ));
static CORB_ERRORS: AtomicU64 = AtomicU64::new(0);

/// Return all discovered host PCI class `0x040300` HDA controllers cached during boot.
pub fn pci_devs() -> ([HostAudioPciDev; HOST_AUDIO_PCI_MAX], usize) {
    *PCI_HDA_DEVS.lock()
}

/// Scan all host PCIe ECAM buses (fallback `0..=255` CF8) for class `0x040300` HDA controllers,
/// cache them, and log each discovery to serial and early GOP.
pub fn scan_pci() -> usize {
    let mut devs = [HostAudioPciDev::default(); HOST_AUDIO_PCI_MAX];
    let mut count = 0usize;
    let (mcfg_base, start_bus, end_bus) = crate::pci::host_ecam_range();
    let (bus_lo, bus_hi) = if mcfg_base != 0 {
        (start_bus, end_bus)
    } else {
        (0u8, 255u8)
    };

    for bus in bus_lo..=bus_hi {
        for dev in 0u8..32 {
            let id0 = crate::pci::host_cfg_read(bus, dev, 0, 0x00);
            if (id0 & 0xFFFF) == 0xFFFF {
                continue;
            }
            let hdr = (crate::pci::host_cfg_read(bus, dev, 0, 0x0C) >> 16) as u8;
            let max_func = if (hdr & 0x80) != 0 { 8u8 } else { 1u8 };
            for func in 0u8..max_func {
                let id = if func == 0 {
                    id0
                } else {
                    crate::pci::host_cfg_read(bus, dev, func, 0x00)
                };
                let vendor = (id & 0xFFFF) as u16;
                if vendor == 0xFFFF || vendor == 0x0000 {
                    continue;
                }
                let device = (id >> 16) as u16;
                let class_reg = crate::pci::host_cfg_read(bus, dev, func, 0x08);
                if !is_hda_class(class_reg) {
                    continue;
                }
                let rev = (class_reg & 0xFF) as u8;
                let bars = [
                    crate::pci::host_cfg_read(bus, dev, func, 0x10),
                    crate::pci::host_cfg_read(bus, dev, func, 0x14),
                    0,
                    0,
                    0,
                    0,
                ];
                let bar0 = match decode_bar(&bars, 0) {
                    Some((pa, false, _)) => pa,
                    _ => 0,
                };
                arch_x86_64::serial_println!(
                    "[hda] pci {:02x}:{:02x}.{} vid:did={:04x}:{:04x} rev={:#04x} bar0={:#x}",
                    bus,
                    dev,
                    func,
                    vendor,
                    device,
                    rev,
                    bar0
                );
                crate::fb::early_log_args(format_args!(
                    "[hda] pci {:02x}:{:02x}.{} vid:did={:04x}:{:04x} rev={:#04x} bar0={:#x}",
                    bus, dev, func, vendor, device, rev, bar0
                ));
                if count < HOST_AUDIO_PCI_MAX {
                    devs[count] = HostAudioPciDev {
                        bar0,
                        vendor,
                        device,
                        bus,
                        dev,
                        func,
                        rev,
                    };
                    count += 1;
                }
            }
        }
    }
    *PCI_HDA_DEVS.lock() = (devs, count);
    count
}

fn log_discovered_controllers(devs: &[HostAudioPciDev], count: usize) {
    for (i, d) in devs[..count].iter().enumerate() {
        arch_x86_64::serial_println!(
            "[hda]   candidate idx={} bdf={:02x}:{:02x}.{} vid:did={:04x}:{:04x}",
            i,
            d.bus,
            d.dev,
            d.func,
            d.vendor,
            d.device
        );
    }
}

/// Probe discovered class `0x040300` HDA controllers honoring `hvos_hda_bdf=` (highest precedence)
/// and `hvos_hda_idx=`, falling back safely to default priority order (onboard Intel/AMD analog
/// first, GPU HDMI fallback) if the requested controller is missing or has no usable output route.
pub fn init_first(hhdm: u64) -> Option<HdaHw> {
    let (devs, count) = *PCI_HDA_DEVS.lock();
    if count == 0 {
        return None;
    }
    let flags = crate::boot::boot_flags();
    let mut bdfs = [(0u8, 0u8, 0u8); HOST_AUDIO_PCI_MAX];
    for (i, d) in devs[..count].iter().enumerate() {
        bdfs[i] = (d.bus, d.dev, d.func);
    }
    let mut skip_idx: Option<usize> = None;
    match resolve_hda_select(flags, &bdfs[..count]) {
        HdaSelectPlan::Preferred(req_idx) => {
            let d = devs[req_idx];
            arch_x86_64::serial_println!(
                "[hda] cmdline override selected idx={} bdf={:02x}:{:02x}.{} vid:did={:04x}:{:04x}",
                req_idx,
                d.bus,
                d.dev,
                d.func,
                d.vendor,
                d.device
            );
            if let Some(hw) = init_one(hhdm, d) {
                return Some(hw);
            }
            arch_x86_64::serial_println!(
                "[hda] WARN: requested controller idx={} ({:02x}:{:02x}.{}) had no usable output route; falling back to default order:",
                req_idx,
                d.bus,
                d.dev,
                d.func
            );
            log_discovered_controllers(&devs, count);
            skip_idx = Some(req_idx);
        }
        HdaSelectPlan::BdfNotFound((b, d, f)) => {
            arch_x86_64::serial_println!(
                "[hda] WARN: requested hvos_hda_bdf={:02x}:{:02x}.{} not found among {} class 0x040300 controllers; falling back:",
                b,
                d,
                f,
                count
            );
            log_discovered_controllers(&devs, count);
        }
        HdaSelectPlan::IdxOutOfRange(idx) => {
            arch_x86_64::serial_println!(
                "[hda] WARN: requested hvos_hda_idx={} out of range (discovered={}); falling back:",
                idx,
                count
            );
            log_discovered_controllers(&devs, count);
        }
        HdaSelectPlan::Default => {}
    }

    // Stable insertion sort of indices `0..count` by `controller_probe_rank`.
    let mut order = [0usize; HOST_AUDIO_PCI_MAX];
    for (i, slot) in order.iter_mut().enumerate().take(count) {
        *slot = i;
    }
    for i in 1..count {
        let key = order[i];
        let key_rank = controller_probe_rank(devs[key].vendor, devs[key].device);
        let mut j = i;
        while j > 0 {
            let prev = order[j - 1];
            if controller_probe_rank(devs[prev].vendor, devs[prev].device) <= key_rank {
                break;
            }
            order[j] = prev;
            j -= 1;
        }
        order[j] = key;
    }
    for &idx in &order[..count] {
        if skip_idx == Some(idx) {
            continue;
        }
        if let Some(hw) = init_one(hhdm, devs[idx]) {
            return Some(hw);
        }
    }
    None
}

impl HdaHw {
    #[inline]
    fn rd8(&self, off: usize) -> u8 {
        // SAFETY: `bar_va` is the uncached HHDM mapping of HDA BAR0 (16 KiB) and `off < 0x4000`.
        unsafe { read_volatile((self.bar_va + off) as *const u8) }
    }

    #[inline]
    fn wr8(&self, off: usize, val: u8) {
        // SAFETY: `bar_va` is the uncached HHDM mapping of HDA BAR0 (16 KiB) and `off < 0x4000`.
        unsafe { write_volatile((self.bar_va + off) as *mut u8, val) }
    }

    #[inline]
    fn wr16(&self, off: usize, val: u16) {
        // SAFETY: `bar_va` is the uncached HHDM mapping of HDA BAR0 (16 KiB) and `off` is 2-aligned.
        unsafe { write_volatile((self.bar_va + off) as *mut u16, val) }
    }

    #[inline]
    fn rd32(&self, off: usize) -> u32 {
        // SAFETY: `bar_va` is the uncached HHDM mapping of HDA BAR0 (16 KiB) and `off` is 4-aligned.
        unsafe { read_volatile((self.bar_va + off) as *const u32) }
    }

    #[inline]
    fn wr32(&self, off: usize, val: u32) {
        // SAFETY: `bar_va` is the uncached HHDM mapping of HDA BAR0 (16 KiB) and `off` is 4-aligned.
        unsafe { write_volatile((self.bar_va + off) as *mut u32, val) }
    }

    /// Live hardware DMA link position (`SD_LPIB`, byte offset within `0..DMA_BYTES`).
    pub fn lpib(&self) -> u32 {
        self.rd32(self.sd_base + SD_LPIB)
    }

    /// Snapshot static & live HDA state for `audio-status` / `hw-report`.
    pub fn info(&self) -> HdaInfo {
        HdaInfo {
            pci: self.pci,
            codec_addr: self.codec_addr,
            codec_id: self.codec_id,
            dac_nid: self.dac_nid,
            pin_nid: self.pin_nid,
            pin_dev: self.pin_dev,
            routes: self.routes,
            running: self.running,
            lpib: self.lpib(),
            corb_err: CORB_ERRORS.load(Ordering::Relaxed),
        }
    }

    /// Write a slice into the cyclic 64 KiB DMA buffer starting at `pos` (wraps modulo `DMA_BYTES`).
    fn write_cyclic(&self, pos: usize, src: &[u8]) {
        let start = pos % DMA_BYTES;
        let first = src.len().min(DMA_BYTES - start);
        // SAFETY: `dma_va` points to the owned 64 KiB DMA buffer; both copies stay within bounds.
        unsafe {
            core::ptr::copy_nonoverlapping(src.as_ptr(), self.dma_va.add(start), first);
            if first < src.len() {
                core::ptr::copy_nonoverlapping(
                    src.as_ptr().add(first),
                    self.dma_va,
                    src.len() - first,
                );
            }
        }
    }

    /// Zero `len` bytes in the cyclic 64 KiB DMA buffer starting at `pos` (wraps modulo `DMA_BYTES`).
    fn zero_cyclic(&self, pos: usize, len: usize) {
        let len = len.min(DMA_BYTES);
        let start = pos % DMA_BYTES;
        let first = len.min(DMA_BYTES - start);
        // SAFETY: `dma_va` points to the owned 64 KiB DMA buffer; both fills stay within bounds.
        unsafe {
            core::ptr::write_bytes(self.dma_va.add(start), 0, first);
            if first < len {
                core::ptr::write_bytes(self.dma_va, 0, len - first);
            }
        }
    }

    /// Reset and reprogram Output Stream 0 (`SDn`) with our cyclic 32-entry BDL (`64 KiB`,
    /// `48 kHz 16-bit stereo`, stream tag `1`, stopped).
    fn program_output_stream(&self) {
        // Halt RUN first.
        let ctl = self.rd32(self.sd_base + SD_CTL) & 0x00FF_FFFF;
        self.wr32(self.sd_base + SD_CTL, ctl & !SD_CTL_RUN);
        let stop_dl = tsc_deadline_ms(RING_TIMEOUT_MS);
        while !tsc_expired(stop_dl) && (self.rd32(self.sd_base + SD_CTL) & SD_CTL_RUN) != 0 {
            core::hint::spin_loop();
        }

        // Assert then de-assert Stream Reset (`SRST`).
        self.wr32(self.sd_base + SD_CTL, SD_CTL_SRST);
        let rst1_dl = tsc_deadline_ms(RING_TIMEOUT_MS);
        while !tsc_expired(rst1_dl) && (self.rd32(self.sd_base + SD_CTL) & SD_CTL_SRST) == 0 {
            core::hint::spin_loop();
        }
        self.wr32(self.sd_base + SD_CTL, 0);
        let rst0_dl = tsc_deadline_ms(RING_TIMEOUT_MS);
        while !tsc_expired(rst0_dl) && (self.rd32(self.sd_base + SD_CTL) & SD_CTL_SRST) != 0 {
            core::hint::spin_loop();
        }
        self.wr8(self.sd_base + SD_STS, SD_STS_CLEAR);

        // Populate BDL entries (32 x 2048 B = 64 KiB, zero IOC interrupts).
        for i in 0..BDL_ENTRIES {
            // SAFETY: `bdl_va` holds `BDL_ENTRIES` 16-byte descriptors in an owned 4 KiB page.
            unsafe {
                write_volatile(
                    self.bdl_va.add(i),
                    BdlEntry {
                        addr: self.dma_pa + (i * SLOT_BYTES) as u64,
                        len: SLOT_BYTES as u32,
                        ioc: 0,
                    },
                );
            }
        }
        fence(Ordering::SeqCst);

        self.wr32(self.sd_base + SD_BDPL, self.bdl_pa as u32);
        self.wr32(self.sd_base + SD_BDPU, (self.bdl_pa >> 32) as u32);
        self.wr32(self.sd_base + SD_CBL, DMA_BYTES as u32);
        self.wr16(self.sd_base + SD_LVI, (BDL_ENTRIES - 1) as u16);
        self.wr16(self.sd_base + SD_FMT, FMT_48KHZ_16BIT_STEREO);
        self.wr32(self.sd_base + SD_CTL, output_sd_ctl(false));
        let _ = self.rd8(self.sd_base + SD_STS);
    }

    /// Submit S16_LE 48 kHz stereo PCM bytes into the cyclic Output Stream 0 DMA buffer.
    /// Returns the number of chunks submitted (for `dma_submits` telemetry).
    pub fn submit_pcm(&mut self, data: &[u8]) -> u64 {
        let aligned = if data.len() >= 4 {
            data.len() & !3
        } else {
            data.len() & !1
        };
        if aligned == 0 {
            return 0;
        }
        let pcm = &data[..aligned];
        if self.running {
            let lpib = (self.lpib() as usize) % DMA_BYTES;
            let buffered = cyclic_buffered(self.write_pos, lpib, DMA_BYTES);
            // If playback caught up or wrapped past our write cursor, resync slightly ahead.
            if buffered < 256 || buffered > DMA_BYTES - SLOT_BYTES * 2 {
                self.write_pos = ((lpib + PREROLL_BYTES) & !3) % DMA_BYTES;
            }
        }
        let mut off = 0usize;
        let mut submits = 0u64;
        while off < pcm.len() {
            let chunk = (pcm.len() - off).min(SLOT_BYTES);
            self.write_cyclic(self.write_pos, &pcm[off..off + chunk]);
            self.write_pos = (self.write_pos + chunk) % DMA_BYTES;
            // Keep one silence slot ahead so a stream pause never replays stale ring audio.
            self.zero_cyclic(self.write_pos, SILENCE_GUARD_BYTES);
            fence(Ordering::SeqCst);

            if !self.running {
                self.preroll_bytes += chunk;
                if self.preroll_bytes >= PREROLL_BYTES {
                    self.running = true;
                    self.wr8(self.sd_base + SD_STS, SD_STS_CLEAR);
                    self.wr32(self.sd_base + SD_CTL, output_sd_ctl(true));
                }
            }
            submits += 1;
            off += chunk;
        }
        submits
    }

    /// Immediately halt Output Stream 0 DMA and zero the 64 KiB DMA buffer.
    pub fn stop_and_zero(&mut self) {
        if !self.running && self.preroll_bytes == 0 && self.write_pos == 0 {
            return;
        }
        self.running = false;
        self.preroll_bytes = 0;
        self.write_pos = 0;
        // SAFETY: `dma_va` is the owned 64 KiB HDA DMA buffer.
        unsafe {
            core::ptr::write_bytes(self.dma_va, 0, DMA_BYTES);
        }
        fence(Ordering::SeqCst);
        self.program_output_stream();
    }

    /// Pad silence ahead of `write_pos` when an active stream briefly produces 0 bytes.
    pub fn pad_silence_if_underrun(&mut self) {
        if !self.running {
            return;
        }
        let lpib = (self.lpib() as usize) % DMA_BYTES;
        let buffered = cyclic_buffered(self.write_pos, lpib, DMA_BYTES);
        if buffered < PREROLL_BYTES {
            self.zero_cyclic(self.write_pos, PREROLL_BYTES);
            self.write_pos = (self.write_pos + PREROLL_BYTES) % DMA_BYTES;
            fence(Ordering::SeqCst);
        }
    }
}

/// Temporary CORB/RIRB verb transport used during boot codec discovery & configuration.
struct CorbRirb {
    bar_va: usize,
    corb: *mut u32,
    rirb: *const RirbEntry,
    corb_entries: usize,
    rirb_entries: usize,
    corb_wp: usize,
    rirb_rp: usize,
}

impl CorbRirb {
    #[inline]
    fn rd16(&self, off: usize) -> u16 {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB) and `off` is 2-aligned.
        unsafe { read_volatile((self.bar_va + off) as *const u16) }
    }

    #[inline]
    fn wr16(&self, off: usize, val: u16) {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB) and `off` is 2-aligned.
        unsafe { write_volatile((self.bar_va + off) as *mut u16, val) }
    }

    #[inline]
    fn wr8(&self, off: usize, val: u8) {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB) and `off < 0x4000`.
        unsafe { write_volatile((self.bar_va + off) as *mut u8, val) }
    }

    fn send_verb(&mut self, cmd: u32) -> Option<u32> {
        let expect_codec = (cmd >> 28) & 0x0F;
        self.corb_wp = (self.corb_wp + 1) % self.corb_entries;
        // SAFETY: `corb_wp < corb_entries <= 256` inside the owned CORB DMA ring.
        unsafe {
            write_volatile(self.corb.add(self.corb_wp), cmd);
        }
        fence(Ordering::SeqCst);
        self.wr16(REG_CORBWP, self.corb_wp as u16);

        let dl = tsc_deadline_ms(VERB_TIMEOUT_MS);
        while !tsc_expired(dl) {
            let wp = (self.rd16(REG_RIRBWP) as usize) % self.rirb_entries;
            while self.rirb_rp != wp {
                self.rirb_rp = (self.rirb_rp + 1) % self.rirb_entries;
                fence(Ordering::SeqCst);
                // SAFETY: `rirb_rp < rirb_entries <= 256` inside the owned RIRB DMA ring.
                let entry = unsafe { read_volatile(self.rirb.add(self.rirb_rp)) };
                self.wr8(REG_RIRBSTS, RIRBSTS_CLEAR);
                let unsol = (entry.resp_ex & (1 << 4)) != 0;
                let codec = entry.resp_ex & 0x0F;
                if !unsol && codec == expect_codec {
                    return Some(entry.response);
                }
            }
            core::hint::spin_loop();
        }
        CORB_ERRORS.fetch_add(1, Ordering::Relaxed);
        None
    }
}

fn init_one(hhdm: u64, dev: HostAudioPciDev) -> Option<HdaHw> {
    if dev.bar0 == 0 {
        return None;
    }

    // Enable Memory Space (bit 1), Bus Master (bit 2), and disable legacy INTx (bit 10).
    let cmd = crate::pci::host_cfg_read(dev.bus, dev.dev, dev.func, 0x04);
    crate::pci::host_cfg_write(
        dev.bus,
        dev.dev,
        dev.func,
        0x04,
        (cmd & 0xFFFF) | 0x0006 | (1 << 10),
    );

    if !crate::nvme::map_mmio_2m(hhdm, dev.bar0)
        || !crate::nvme::map_mmio_2m(hhdm, dev.bar0.saturating_add(0x3FFF))
    {
        arch_x86_64::serial_println!(
            "[hda] {:02x}:{:02x}.{} failed to map BAR0={:#x}",
            dev.bus,
            dev.dev,
            dev.func,
            dev.bar0
        );
        return None;
    }

    let bar_va = (hhdm + dev.bar0) as usize;
    let rd8 = |off: usize| -> u8 {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB).
        unsafe { read_volatile((bar_va + off) as *const u8) }
    };
    let wr8 = |off: usize, v: u8| {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB).
        unsafe { write_volatile((bar_va + off) as *mut u8, v) }
    };
    let rd16 = |off: usize| -> u16 {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB), 2-aligned.
        unsafe { read_volatile((bar_va + off) as *const u16) }
    };
    let wr16 = |off: usize, v: u16| {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB), 2-aligned.
        unsafe { write_volatile((bar_va + off) as *mut u16, v) }
    };
    let rd32 = |off: usize| -> u32 {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB), 4-aligned.
        unsafe { read_volatile((bar_va + off) as *const u32) }
    };
    let wr32 = |off: usize, v: u32| {
        // SAFETY: `bar_va` is uncached HHDM BAR0 MMIO (16 KiB), 4-aligned.
        unsafe { write_volatile((bar_va + off) as *mut u32, v) }
    };

    let gcap_raw = rd16(REG_GCAP);
    if gcap_raw == 0 || gcap_raw == 0xFFFF {
        return None;
    }
    let gcap = decode_gcap(gcap_raw);
    let sd_base = output_stream_base(gcap_raw)?;

    // Mask all interrupts and wake events before controller reset.
    wr32(REG_INTCTL, 0);
    wr16(REG_WAKEEN, 0);
    wr32(REG_SSYNC, 0);
    wr32(REG_DPLBASE, 0);
    wr32(REG_DPUBASE, 0);

    // Clear stale codec state bits BEFORE entering link reset (writing STATESTS after CRST=0
    // wipes codec-presence bits that QEMU `intel_hda_reset()` asserts on the 1->0 transition).
    wr16(REG_STATESTS, 0x7FFF);

    // Put controller into reset (`GCTL.CRST = 0`).
    wr32(REG_GCTL, rd32(REG_GCTL) & !GCTL_CRST);
    let r0_dl = tsc_deadline_ms(RESET_TIMEOUT_MS);
    while !tsc_expired(r0_dl) && (rd32(REG_GCTL) & GCTL_CRST) != 0 {
        core::hint::spin_loop();
    }
    if (rd32(REG_GCTL) & GCTL_CRST) != 0 {
        arch_x86_64::serial_println!(
            "[hda] {:02x}:{:02x}.{} CRST=0 timeout",
            dev.bus,
            dev.dev,
            dev.func
        );
        return None;
    }

    // Hold CRST low briefly (~1 ms >= 100 us spec minimum), then release reset (`GCTL.CRST = 1`).
    let hold_dl = tsc_deadline_ms(1);
    while !tsc_expired(hold_dl) {
        core::hint::spin_loop();
    }
    wr32(REG_GCTL, GCTL_CRST);
    let r1_dl = tsc_deadline_ms(RESET_TIMEOUT_MS);
    while !tsc_expired(r1_dl) && (rd32(REG_GCTL) & GCTL_CRST) == 0 {
        core::hint::spin_loop();
    }
    if (rd32(REG_GCTL) & GCTL_CRST) == 0 {
        arch_x86_64::serial_println!(
            "[hda] {:02x}:{:02x}.{} CRST=1 timeout",
            dev.bus,
            dev.dev,
            dev.func
        );
        return None;
    }

    // Wait for at least one codec to assert its `STATESTS` bit (spec: >= 521 us), then settle 1 ms.
    let st_dl = tsc_deadline_ms(STATESTS_TIMEOUT_MS);
    let mut statests = 0u16;
    while !tsc_expired(st_dl) {
        statests = rd16(REG_STATESTS) & 0x7FFF;
        if statests != 0 {
            break;
        }
        core::hint::spin_loop();
    }
    let settle_dl = tsc_deadline_ms(1);
    while !tsc_expired(settle_dl) {
        core::hint::spin_loop();
    }
    statests |= rd16(REG_STATESTS) & 0x7FFF;
    if statests == 0 {
        arch_x86_64::serial_println!(
            "[hda] {:02x}:{:02x}.{} no codecs in STATESTS",
            dev.bus,
            dev.dev,
            dev.func
        );
        return None;
    }

    // Re-confirm interrupts masked after reset.
    wr32(REG_INTCTL, 0);
    wr16(REG_WAKEEN, 0);

    let (corb_code, corb_entries) = select_ring_size(rd8(REG_CORBSIZE))?;
    let (rirb_code, rirb_entries) = select_ring_size(rd8(REG_RIRBSIZE))?;

    // Allocate boot DMA pages once (free everything cleanly if codec discovery fails).
    let corb_rirb_pa = alloc_zero_pages(hhdm, 1)?;
    let Some(bdl_pa) = alloc_zero_pages(hhdm, 1) else {
        free_pages(corb_rirb_pa, 1);
        return None;
    };
    let Some(dma_pa) = alloc_zero_pages(hhdm, DMA_PAGES) else {
        free_pages(bdl_pa, 1);
        free_pages(corb_rirb_pa, 1);
        return None;
    };

    let cleanup = |corb_rirb_pa: u64, bdl_pa: u64, dma_pa: u64| {
        wr8(REG_CORBCTL, 0);
        wr8(REG_RIRBCTL, 0);
        free_pages(dma_pa, DMA_PAGES);
        free_pages(bdl_pa, 1);
        free_pages(corb_rirb_pa, 1);
    };

    if !gcap.addr64 && ((corb_rirb_pa | bdl_pa | dma_pa) >> 32) != 0 {
        cleanup(corb_rirb_pa, bdl_pa, dma_pa);
        return None;
    }

    // Stop CORB and RIRB DMA engines before reprogramming base addresses.
    wr8(REG_CORBCTL, 0);
    wr8(REG_RIRBCTL, 0);
    let stop_dl = tsc_deadline_ms(RING_TIMEOUT_MS);
    while !tsc_expired(stop_dl)
        && ((rd8(REG_CORBCTL) & CORBCTL_RUN) != 0 || (rd8(REG_RIRBCTL) & RIRBCTL_DMAEN) != 0)
    {
        core::hint::spin_loop();
    }

    let corb_pa = corb_rirb_pa + CORB_OFFSET as u64;
    let rirb_pa = corb_rirb_pa + RIRB_OFFSET as u64;
    wr32(REG_CORBLBASE, corb_pa as u32);
    wr32(REG_CORBUBASE, (corb_pa >> 32) as u32);
    wr8(REG_CORBSIZE, (rd8(REG_CORBSIZE) & 0xFC) | corb_code);

    // Reset CORB Read Pointer (`CORBRP.RST` 1 -> 0, bounded waits for QEMU & real AMD/Intel quirks).
    wr16(REG_CORBRP, CORBRP_RST);
    let cr1_dl = tsc_deadline_ms(2);
    while !tsc_expired(cr1_dl) && (rd16(REG_CORBRP) & CORBRP_RST) == 0 {
        core::hint::spin_loop();
    }
    wr16(REG_CORBRP, 0);
    let cr0_dl = tsc_deadline_ms(2);
    while !tsc_expired(cr0_dl) && (rd16(REG_CORBRP) & CORBRP_RST) != 0 {
        core::hint::spin_loop();
    }
    let init_corb_wp = (rd16(REG_CORBRP) & 0xFF) as usize % corb_entries;
    wr16(REG_CORBWP, init_corb_wp as u16);
    wr8(REG_CORBSTS, 0x01);

    // Program RIRB base, size, reset write pointer, disable response interrupts.
    wr32(REG_RIRBLBASE, rirb_pa as u32);
    wr32(REG_RIRBUBASE, (rirb_pa >> 32) as u32);
    wr8(REG_RIRBSIZE, (rd8(REG_RIRBSIZE) & 0xFC) | rirb_code);
    wr16(REG_RIRBWP, RIRBWP_RST);
    wr16(REG_RINTCNT, 0xFF);
    wr8(REG_RIRBSTS, RIRBSTS_CLEAR);
    let init_rirb_rp = (rd16(REG_RIRBWP) & 0xFF) as usize % rirb_entries;

    fence(Ordering::SeqCst);
    wr8(REG_CORBCTL, CORBCTL_RUN);
    wr8(REG_RIRBCTL, RIRBCTL_DMAEN);

    let mut bus = CorbRirb {
        bar_va,
        corb: (hhdm + corb_pa) as *mut u32,
        rirb: (hhdm + rirb_pa) as *const RirbEntry,
        corb_entries,
        rirb_entries,
        corb_wp: init_corb_wp,
        rirb_rp: init_rirb_rp,
    };

    let Some((codec_addr, codec_id, primary, routes_configured)) =
        configure_first_output_codec(&mut bus, statests)
    else {
        arch_x86_64::serial_println!(
            "[hda] {:02x}:{:02x}.{} statests={:#06x}: no usable output DAC+Pin",
            dev.bus,
            dev.dev,
            dev.func,
            statests
        );
        cleanup(corb_rirb_pa, bdl_pa, dma_pa);
        return None;
    };

    // Stop CORB/RIRB DMA after codec setup; runtime audio uses Output Stream 0 DMA only.
    wr8(REG_CORBCTL, 0);
    wr8(REG_RIRBCTL, 0);
    wr32(REG_INTCTL, 0);

    let hw = HdaHw {
        bar_va,
        sd_base,
        pci: dev,
        codec_addr,
        codec_id,
        dac_nid: primary.dac_nid,
        pin_nid: primary.pin_nid,
        pin_dev: primary.pin_dev,
        routes: routes_configured,
        corb_rirb_pa,
        bdl_va: (hhdm + bdl_pa) as *mut BdlEntry,
        bdl_pa,
        dma_va: (hhdm + dma_pa) as *mut u8,
        dma_pa,
        write_pos: 0,
        running: false,
        preroll_bytes: 0,
        active_dom: hv_abi::FOCUS_NONE,
    };
    hw.program_output_stream();

    arch_x86_64::serial_println!(
        "[hda] ready {:02x}:{:02x}.{} vid:did={:04x}:{:04x} codec={} id={:#010x} dac={} pin={} ({}) routes={} digital={} pres={} eld={} eapd={} sd={:#x} rate=48000 ch=2",
        dev.bus,
        dev.dev,
        dev.func,
        dev.vendor,
        dev.device,
        codec_addr,
        codec_id,
        primary.dac_nid,
        primary.pin_nid,
        pin_dev_name(primary.pin_dev),
        routes_configured,
        u8::from(primary.pin_digital),
        u8::from(primary.pin_pres),
        u8::from(primary.pin_eld),
        u8::from((primary.pin_cap & PIN_CAP_EAPD) != 0),
        sd_base
    );
    if primary.pin_digital && !primary.pin_pres && !primary.pin_eld {
        arch_x86_64::serial_println!(
            "[hda] hdmi note: {:02x}:{:02x}.{} codec={} pin={} reports no active ELD/sink connected (pres=0 eld=0)",
            dev.bus,
            dev.dev,
            dev.func,
            codec_addr,
            primary.pin_nid
        );
    }
    crate::fb::early_log_args(format_args!(
        "[hda] {:02x}:{:02x}.{} codec={} dac={} pin={} ({}) routes={}",
        dev.bus,
        dev.dev,
        dev.func,
        codec_addr,
        primary.dac_nid,
        primary.pin_nid,
        pin_dev_name(primary.pin_dev),
        routes_configured
    ));
    Some(hw)
}

fn read_conn_list(bus: &mut CorbRirb, codec: u8, nid: u8, out: &mut [u8; MAX_CONNS]) -> usize {
    let Some(clen_raw) = bus.send_verb(verb_get_param(codec, nid, PARAM_CONN_LIST_LEN)) else {
        return 0;
    };
    let long_form = (clen_raw & 0x80) != 0;
    let total = ((clen_raw & 0x7F) as usize).min(MAX_CONNS);
    let mut i = 0usize;
    if long_form {
        while i < total {
            let Some(word) = bus.send_verb(verb_12(codec, nid, VERB_GET_CONN_LIST, i as u8)) else {
                break;
            };
            out[i] = (word & 0xFF) as u8;
            if i + 1 < total {
                out[i + 1] = ((word >> 16) & 0xFF) as u8;
            }
            i += 2;
        }
    } else {
        while i < total {
            let Some(word) = bus.send_verb(verb_12(codec, nid, VERB_GET_CONN_LIST, i as u8)) else {
                break;
            };
            for b in 0..4 {
                if i + b < total {
                    out[i + b] = ((word >> (b * 8)) & 0xFF) as u8;
                }
            }
            i += 4;
        }
    }
    total
}

fn configure_first_output_codec(
    bus: &mut CorbRirb,
    statests: u16,
) -> Option<(u8, u32, OutputRoute, u8)> {
    for codec in 0u8..15 {
        if (statests & (1u16 << codec)) == 0 {
            continue;
        }
        let Some(codec_id) = bus.send_verb(verb_get_param(codec, 0, PARAM_VENDOR_ID)) else {
            continue;
        };
        if codec_id == 0 || codec_id == 0xFFFF_FFFF {
            continue;
        }
        let Some(root_nc) = bus.send_verb(verb_get_param(codec, 0, PARAM_NODE_COUNT)) else {
            continue;
        };
        let (fg_start, fg_count) = decode_node_count(root_nc);
        for fg_off in 0..fg_count {
            let afg = fg_start.wrapping_add(fg_off);
            let Some(fg_type) = bus.send_verb(verb_get_param(codec, afg, PARAM_FN_GROUP_TYPE))
            else {
                continue;
            };
            if (fg_type & 0xFF) != u32::from(FN_GROUP_AUDIO) {
                continue;
            }
            // Power up the Audio Function Group (`D0`).
            let _ = bus.send_verb(verb_set_power_d0(codec, afg));

            let Some(w_nc) = bus.send_verb(verb_get_param(codec, afg, PARAM_NODE_COUNT)) else {
                continue;
            };
            let (w_start, w_count) = decode_node_count(w_nc);
            let n_widgets = (w_count as usize).min(MAX_WIDGETS);
            let mut widgets = [WidgetInfo::default(); MAX_WIDGETS];
            let afg_out_amp = bus
                .send_verb(verb_get_param(codec, afg, PARAM_OUT_AMP_CAP))
                .unwrap_or(0);

            for (idx, w) in widgets.iter_mut().enumerate().take(n_widgets) {
                let nid = w_start.wrapping_add(idx as u8);
                let aw_cap = bus
                    .send_verb(verb_get_param(codec, nid, PARAM_AW_CAP))
                    .unwrap_or(0);
                let wtype = widget_type(aw_cap);
                let mut pin_cap = 0u32;
                let mut cfg_def = 0u32;
                if wtype == WTYPE_PIN_COMPLEX {
                    pin_cap = bus
                        .send_verb(verb_get_param(codec, nid, PARAM_PIN_CAP))
                        .unwrap_or(0);
                    cfg_def = bus
                        .send_verb(verb_12(codec, nid, VERB_GET_CONFIG_DEFAULT, 0))
                        .unwrap_or(0);
                }
                let out_amp_cap = if (aw_cap & (1 << 2)) != 0 {
                    let cap = bus
                        .send_verb(verb_get_param(codec, nid, PARAM_OUT_AMP_CAP))
                        .unwrap_or(0);
                    if cap != 0 { cap } else { afg_out_amp }
                } else {
                    0
                };
                let mut conns = [0u8; MAX_CONNS];
                let conn_len = if (aw_cap & (1 << 8)) != 0 {
                    read_conn_list(bus, codec, nid, &mut conns)
                } else {
                    0
                };
                *w = WidgetInfo {
                    nid,
                    wtype,
                    aw_cap,
                    pin_cap,
                    cfg_def,
                    out_amp_cap,
                    conns,
                    conn_len,
                };
            }

            let find_widget = |nid: u8| -> Option<&WidgetInfo> {
                widgets[..n_widgets].iter().find(|w| w.nid == nid)
            };

            // Collect candidate output routes (Pin -> DAC or Pin -> Mixer/Selector -> DAC).
            let mut routes: [Option<OutputRoute>; 8] = [None; 8];
            let mut n_routes = 0usize;
            for w in &widgets[..n_widgets] {
                if w.wtype != WTYPE_PIN_COMPLEX {
                    continue;
                }
                let Some((rank, pin_dev)) = output_pin_rank(w.pin_cap, w.cfg_def) else {
                    continue;
                };
                let pin_digital = is_digital_pin(w.pin_cap, pin_dev);
                let (pin_pres, pin_eld) = if pin_digital {
                    let sense = bus.send_verb(verb_get_pin_sense(codec, w.nid)).unwrap_or(0);
                    (pin_sense_presence(sense), pin_sense_eld_valid(sense))
                } else {
                    (false, false)
                };
                let mut found: Option<OutputRoute> = None;
                // Pass 1: direct connection from Pin to Audio Output DAC.
                for (ci, &src_nid) in w.conns[..w.conn_len].iter().enumerate() {
                    if let Some(dac) = find_widget(src_nid)
                        && dac.wtype == WTYPE_AUDIO_OUT
                    {
                        found = Some(OutputRoute {
                            rank,
                            pin_nid: w.nid,
                            pin_dev,
                            pin_cap: w.pin_cap,
                            pin_conn_idx: ci as u8,
                            pin_conn_len: w.conn_len,
                            pin_digital,
                            pin_pres,
                            pin_eld,
                            mid_nid: None,
                            mid_wtype: 0,
                            mid_conn_idx: 0,
                            mid_out_amp: 0,
                            dac_nid: dac.nid,
                            dac_aw_cap: dac.aw_cap,
                            dac_out_amp: dac.out_amp_cap,
                        });
                        break;
                    }
                }
                // Pass 2: 1-hop through an Audio Mixer or Audio Selector.
                if found.is_none() {
                    'mid_loop: for (ci, &mid_nid) in w.conns[..w.conn_len].iter().enumerate() {
                        if let Some(mid) = find_widget(mid_nid)
                            && (mid.wtype == WTYPE_AUDIO_MIX || mid.wtype == WTYPE_AUDIO_SEL)
                        {
                            for (mci, &src_nid) in mid.conns[..mid.conn_len].iter().enumerate() {
                                if let Some(dac) = find_widget(src_nid)
                                    && dac.wtype == WTYPE_AUDIO_OUT
                                {
                                    found = Some(OutputRoute {
                                        rank,
                                        pin_nid: w.nid,
                                        pin_dev,
                                        pin_cap: w.pin_cap,
                                        pin_conn_idx: ci as u8,
                                        pin_conn_len: w.conn_len,
                                        pin_digital,
                                        pin_pres,
                                        pin_eld,
                                        mid_nid: Some(mid.nid),
                                        mid_wtype: mid.wtype,
                                        mid_conn_idx: mci as u8,
                                        mid_out_amp: mid.out_amp_cap,
                                        dac_nid: dac.nid,
                                        dac_aw_cap: dac.aw_cap,
                                        dac_out_amp: dac.out_amp_cap,
                                    });
                                    break 'mid_loop;
                                }
                            }
                        }
                    }
                }
                if let Some(r) = found
                    && n_routes < routes.len()
                {
                    routes[n_routes] = Some(r);
                    n_routes += 1;
                }
            }

            if n_routes == 0 {
                continue;
            }

            // Sort discovered routes by `(rank, !eld, !pres)` so analog stays preferred on
            // analog codecs while HDMI/DP codecs prioritize pins with an active sink/ELD.
            let route_key = |r: OutputRoute| (r.rank, !r.pin_eld, !r.pin_pres);
            for i in 1..n_routes {
                let key = routes[i].unwrap();
                let mut j = i;
                while j > 0 && route_key(routes[j - 1].unwrap()) > route_key(key) {
                    routes[j] = routes[j - 1];
                    j -= 1;
                }
                routes[j] = Some(key);
            }

            let primary = routes[0].unwrap();
            let primary_analog = primary.rank <= 2;
            let mut configured = 0u8;

            // Enable the primary route plus up to 3 matching routes (e.g. rear Line-Out AND
            // front-panel HP on Realtek desktop boards) all bound to Stream 1.
            for r in routes[..n_routes].iter().flatten() {
                if configured >= 4 {
                    break;
                }
                if configured > 0 && primary_analog && r.rank > 2 {
                    break;
                }
                apply_route(bus, codec, r);
                configured += 1;
            }
            return Some((codec, codec_id, primary, configured));
        }
    }
    None
}

fn apply_route(bus: &mut CorbRirb, codec: u8, r: &OutputRoute) {
    // 1. Power up & configure DAC (48 kHz 16-bit stereo, Output Stream 1, channel 0).
    let _ = bus.send_verb(verb_set_power_d0(codec, r.dac_nid));
    let _ = bus.send_verb(verb_set_conv_fmt(codec, r.dac_nid, FMT_48KHZ_16BIT_STEREO));
    let _ = bus.send_verb(verb_set_stream_chan(codec, r.dac_nid, OUTPUT_STREAM_TAG, 0));
    let dac_gain = safe_amp_gain(r.dac_out_amp);
    let _ = bus.send_verb(verb_set_amp_out(codec, r.dac_nid, dac_gain));
    if widget_is_digital(r.dac_aw_cap) {
        let _ = bus.send_verb(verb_set_digi_enable(codec, r.dac_nid));
    }

    // 2. Power up & unmute intermediate Mixer/Selector if present.
    if let Some(mid) = r.mid_nid {
        let _ = bus.send_verb(verb_set_power_d0(codec, mid));
        if r.mid_wtype == WTYPE_AUDIO_SEL {
            let _ = bus.send_verb(verb_set_conn_select(codec, mid, r.mid_conn_idx));
        }
        let mid_gain = safe_amp_gain(r.mid_out_amp);
        let _ = bus.send_verb(verb_set_amp_out(codec, mid, mid_gain));
        let _ = bus.send_verb(verb_set_amp_in(codec, mid, r.mid_conn_idx, 0));
    }

    // 3. Power up, route, unmute, and enable the Output Pin Complex (plus HP amp / EAPD).
    let _ = bus.send_verb(verb_set_power_d0(codec, r.pin_nid));
    if r.pin_conn_len > 1 {
        let _ = bus.send_verb(verb_set_conn_select(codec, r.pin_nid, r.pin_conn_idx));
    }
    let _ = bus.send_verb(verb_set_amp_out(codec, r.pin_nid, 0));
    let mut pin_ctl = PIN_CTL_OUT_EN;
    if (r.pin_cap & PIN_CAP_HP) != 0 {
        pin_ctl |= PIN_CTL_HP_EN;
    }
    let _ = bus.send_verb(verb_set_pin_ctl(codec, r.pin_nid, pin_ctl));
    if (r.pin_cap & PIN_CAP_EAPD) != 0 {
        let _ = bus.send_verb(verb_set_eapd(codec, r.pin_nid));
    }
}

fn alloc_zero_pages(hhdm: u64, count: usize) -> Option<u64> {
    let pa = crate::memory::FRAMES
        .lock()
        .as_mut()?
        .alloc_contiguous(count as u64, 1)?;
    // SAFETY: `pa` is `count` freshly allocated contiguous 4 KiB physical frames in HHDM.
    unsafe { core::ptr::write_bytes((hhdm + pa) as *mut u8, 0, count * PAGE) };
    Some(pa)
}

fn free_pages(pa: u64, count: usize) {
    if let Some(f) = crate::memory::FRAMES.lock().as_mut() {
        let _ = f.free_contiguous(pa, count as u64);
    }
}

fn tsc_deadline_ms(ms: u64) -> u64 {
    let khz = u64::from(crate::cpuid::tsc_khz().max(1_000_000));
    arch_x86_64::cpu::rdtsc().wrapping_add(ms.saturating_mul(khz))
}

fn tsc_expired(deadline: u64) -> bool {
    (arch_x86_64::cpu::rdtsc().wrapping_sub(deadline) as i64) >= 0
}
