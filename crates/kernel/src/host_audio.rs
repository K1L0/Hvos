//! Bare-metal host audio sink driver (`Intel 82801AA AC97` `8086:2415` / `Intel HDA` `8086:2668`,
//! card 33.2) and focus-gated multi-domain PCM mixer (`host_audio_pump`).
//!
//! Scans PCI buses `0..8` during boot [`init`], enables Bus Master + I/O Space on Intel AC97,
//! resets the mixer and programs 48 kHz 16-bit stereo PCM output with a 32-entry Buffer Descriptor
//! List (BDL) and 64 KiB DMA buffer allocated once at boot (zero runtime frame allocations).
//! When no hardware audio controller is present, falls back cleanly to a deterministic null sink
//! counter so headless tests and focus-isolation verification always work.

use core::arch::asm;
use core::sync::atomic::{Ordering, fence};

use crate::smp::IrqSpinLock;

const PCI_CONFIG_ADDR: u16 = 0x0CF8;
const PCI_CONFIG_DATA: u16 = 0x0CFC;

const INTEL_VENDOR: u16 = 0x8086;
const DEV_AC97: u16 = 0x2415;

// AC97 Mixer (NAMBAR / BAR0) registers.
const AC97_MIXER_RESET: u16 = 0x00;
const AC97_MASTER_VOL: u16 = 0x02;
const AC97_PCM_OUT_VOL: u16 = 0x18;
const AC97_FRONT_DAC_RATE: u16 = 0x2C;

// AC97 Bus Master (NABMBAR / BAR1) PCM Out (PO) registers.
const AC97_PO_BDBAR: u16 = 0x10;
const AC97_PO_CIV: u16 = 0x14;
const AC97_PO_LVI: u16 = 0x15;
const AC97_PO_SR: u16 = 0x16;
const AC97_PO_CR: u16 = 0x1B;
const AC97_GLOB_CNT: u16 = 0x2C;

const AC97_SR_DCH: u16 = 1 << 0; // DMA Controller Halted
const AC97_CR_RPBM: u8 = 1 << 0; // Run/Pause Bus Master
const AC97_CR_RR: u8 = 1 << 1; // Reset Registers

const BDL_ENTRIES: usize = 32;
const SLOT_BYTES: usize = 2048; // 1024 i16 samples = 512 stereo frames per BDL entry (~10.67 ms)
const DMA_PAGES: usize = (BDL_ENTRIES * SLOT_BYTES) / 4096; // 16 pages = 64 KiB
/// Minimum PCM pre-roll (~21.3 ms = 2 BDL slots) before asserting AC97 `RUN` (`AC97_CR_RPBM`).
const PREROLL_BYTES: usize = SLOT_BYTES * 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Ac97BdlEntry {
    addr: u32,
    samples: u16,
    flags: u16,
}

struct Ac97Hw {
    bus: u8,
    dev: u8,
    rev: u8,
    nambar: u16,
    nabmbar: u16,
    bdl_va: *mut Ac97BdlEntry,
    bdl_pa: u32,
    dma_va: *mut u8,
    dma_pa: u32,
    next_slot: usize,
    running: bool,
    preroll_bytes: usize,
    active_dom: u32,
}

impl Ac97Hw {
    /// Zero-fill a single BDL slot, optionally copy `pcm` (up to `SLOT_BYTES`) into it,
    /// publish a full `SLOT_BYTES` descriptor, and advance `LVI` + `next_slot`.
    fn push_slot(&mut self, pcm: &[u8]) {
        let copy_len = pcm.len().min(SLOT_BYTES);
        let slot = self.next_slot;
        let slot_off = slot * SLOT_BYTES;
        // SAFETY: `slot < BDL_ENTRIES` and `copy_len <= SLOT_BYTES`, so `dma_va + slot_off`
        // and `bdl_va + slot` are strictly inside the boot-allocated AC97 DMA buffers.
        unsafe {
            core::ptr::write_bytes(self.dma_va.add(slot_off), 0, SLOT_BYTES);
            if copy_len > 0 {
                core::ptr::copy_nonoverlapping(pcm.as_ptr(), self.dma_va.add(slot_off), copy_len);
            }
            core::ptr::write_volatile(
                self.bdl_va.add(slot),
                Ac97BdlEntry {
                    addr: self.dma_pa + slot_off as u32,
                    samples: (SLOT_BYTES / 2) as u16,
                    flags: 0,
                },
            );
        }
        fence(Ordering::SeqCst);
        outb(self.nabmbar + AC97_PO_LVI, slot as u8);
        self.next_slot = (slot + 1) % BDL_ENTRIES;
    }

    /// Immediately clear AC97 `RUN`, reset PCM Out DMA state, and zero all BDL DMA buffers so no
    /// stale PCM tail can play after stream stop, focus change, or domain teardown.
    fn stop_and_zero(&mut self) {
        if !self.running && self.preroll_bytes == 0 && self.next_slot == 0 {
            return;
        }
        outb(self.nabmbar + AC97_PO_CR, 0x00);
        outb(self.nabmbar + AC97_PO_CR, AC97_CR_RR);
        for _ in 0..10_000 {
            if (inb(self.nabmbar + AC97_PO_CR) & AC97_CR_RR) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        outw(self.nabmbar + AC97_PO_SR, 0x1C);
        // SAFETY: `bdl_va` (4 KiB) and `dma_va` (64 KiB) are boot-allocated, HHDM-mapped
        // host buffers owned exclusively by `HOST_AUDIO`.
        unsafe {
            core::ptr::write_bytes(self.dma_va, 0, BDL_ENTRIES * SLOT_BYTES);
            core::ptr::write_bytes(
                self.bdl_va as *mut u8,
                0,
                BDL_ENTRIES * core::mem::size_of::<Ac97BdlEntry>(),
            );
        }
        fence(Ordering::SeqCst);
        outl(self.nabmbar + AC97_PO_BDBAR, self.bdl_pa);
        self.next_slot = 0;
        self.running = false;
        self.preroll_bytes = 0;
    }

    /// If AC97 is actively running and has caught up to `LVI` (or halted on underrun) while the
    /// focused stream is still open, push a zero-filled silence slot so hardware never starves.
    fn pad_silence_if_underrun(&mut self) {
        if !self.running {
            return;
        }
        let sr = inw(self.nabmbar + AC97_PO_SR);
        let civ = (inb(self.nabmbar + AC97_PO_CIV) as usize) % BDL_ENTRIES;
        let last_valid = (self.next_slot + BDL_ENTRIES - 1) % BDL_ENTRIES;
        if (sr & AC97_SR_DCH) != 0 || civ == last_valid {
            self.push_slot(&[]);
            outb(self.nabmbar + AC97_PO_CR, AC97_CR_RPBM);
        }
    }
}

// SAFETY: `Ac97Hw` is only accessed while holding `HOST_AUDIO`'s `IrqSpinLock`.
unsafe impl Send for Ac97Hw {}

struct HostAudioState {
    backend: u32,
    ac97: Option<Ac97Hw>,
    hda: Option<crate::hda::HdaHw>,
    focused_bytes: u64,
    focused_nonzero: u64,
    muted_bg_bytes: u64,
    muted_bg_samples: u64,
    dma_submits: u64,
    /// Card 45.1: pure-logic desktop mixer state (mute, focus, per-tab frames/bytes).
    mixer: virtio_modern::audio::Mixer,
}

impl HostAudioState {
    const fn new() -> Self {
        Self {
            backend: hv_abi::AUDIO_BACKEND_NONE,
            ac97: None,
            hda: None,
            focused_bytes: 0,
            focused_nonzero: 0,
            muted_bg_bytes: 0,
            muted_bg_samples: 0,
            dma_submits: 0,
            mixer: virtio_modern::audio::Mixer::new(),
        }
    }
}

static HOST_AUDIO: IrqSpinLock<HostAudioState> = IrqSpinLock::new(HostAudioState::new());

fn pci_addr(bus: u8, dev: u8, func: u8, reg: u8) -> u32 {
    0x8000_0000
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((reg as u32) & 0xFC)
}

fn pci_read32(bus: u8, dev: u8, func: u8, reg: u8) -> u32 {
    let addr = pci_addr(bus, dev, func, reg);
    let val: u32;
    // SAFETY: Standard PCI mechanism #1 config space I/O at 0x0CF8/0x0CFC in CPL 0.
    unsafe {
        asm!("out dx, eax", in("dx") PCI_CONFIG_ADDR, in("eax") addr, options(nomem, nostack));
        asm!("in eax, dx", in("dx") PCI_CONFIG_DATA, out("eax") val, options(nomem, nostack));
    }
    val
}

fn pci_write32(bus: u8, dev: u8, func: u8, reg: u8, val: u32) {
    let addr = pci_addr(bus, dev, func, reg);
    // SAFETY: Standard PCI mechanism #1 config space write at 0x0CF8/0x0CFC in CPL 0.
    unsafe {
        asm!("out dx, eax", in("dx") PCI_CONFIG_ADDR, in("eax") addr, options(nomem, nostack));
        asm!("out dx, eax", in("dx") PCI_CONFIG_DATA, in("eax") val, options(nomem, nostack));
    }
}

#[inline]
fn outb(port: u16, val: u8) {
    // SAFETY: CPL 0 host PCI I/O port write on the probed AC97 BAR.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") val, options(nomem, nostack));
    }
}

#[inline]
fn inb(port: u16) -> u8 {
    let val: u8;
    // SAFETY: CPL 0 host PCI I/O port read on the probed AC97 BAR.
    unsafe {
        asm!("in al, dx", in("dx") port, out("al") val, options(nomem, nostack));
    }
    val
}

#[inline]
fn outw(port: u16, val: u16) {
    // SAFETY: CPL 0 host PCI I/O port write on the probed AC97 BAR.
    unsafe {
        asm!("out dx, ax", in("dx") port, in("ax") val, options(nomem, nostack));
    }
}

#[inline]
fn inw(port: u16) -> u16 {
    let val: u16;
    // SAFETY: CPL 0 host PCI I/O port read on the probed AC97 BAR.
    unsafe {
        asm!("in ax, dx", in("dx") port, out("ax") val, options(nomem, nostack));
    }
    val
}

#[inline]
fn outl(port: u16, val: u32) {
    // SAFETY: CPL 0 host PCI I/O port write on the probed AC97 BAR.
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") val, options(nomem, nostack));
    }
}

/// Probe host PCI/PCIe buses in safe order: `AC97 (8086:2415)` -> `HDA (class 0x040300)` ->
/// `null` fallback. Always scans PCIe ECAM for all class `0x040300` HDA controllers for
/// `audio-status` / `hw-report`, and allocates DMA buffers once at boot.
pub fn init(hhdm: u64) {
    let hda_count = crate::hda::scan_pci();

    let mut found_ac97: Option<(u8, u8, u8)> = None;
    for bus in 0u8..8 {
        for dev in 0u8..32 {
            let id = pci_read32(bus, dev, 0, 0x00);
            let vendor = (id & 0xFFFF) as u16;
            let device = (id >> 16) as u16;
            if vendor == INTEL_VENDOR && device == DEV_AC97 {
                let rev = (pci_read32(bus, dev, 0, 0x08) & 0xFF) as u8;
                found_ac97 = Some((bus, dev, rev));
                break;
            }
        }
        if found_ac97.is_some() {
            break;
        }
    }

    if let Some((bus, dev, rev)) = found_ac97 {
        let cmd = pci_read32(bus, dev, 0, 0x04);
        pci_write32(bus, dev, 0, 0x04, cmd | 0x05); // I/O Space + Bus Master
        let bar0 = pci_read32(bus, dev, 0, 0x10);
        let bar1 = pci_read32(bus, dev, 0, 0x14);
        let nambar = (bar0 & !0x3) as u16;
        let nabmbar = (bar1 & !0x3) as u16;
        if nambar != 0 && nabmbar != 0 {
            let (bdl_pa, dma_pa) = {
                let mut frames = crate::memory::FRAMES.lock();
                let Some(fa) = frames.as_mut() else {
                    return;
                };
                let Some(bdl_pa) = fa.alloc_contiguous(1, 1) else {
                    return;
                };
                let Some(dma_pa) = fa.alloc_contiguous(DMA_PAGES as u64, 1) else {
                    return;
                };
                (bdl_pa, dma_pa)
            };
            let bdl_va = (hhdm + bdl_pa) as *mut Ac97BdlEntry;
            let dma_va = (hhdm + dma_pa) as *mut u8;
            // SAFETY: `bdl_pa` (4 KiB) and `dma_pa` (64 KiB) are freshly allocated, HHDM-mapped
            // host frames owned exclusively by `HOST_AUDIO` for the lifetime of the kernel.
            unsafe {
                core::ptr::write_bytes(bdl_va as *mut u8, 0, 4096);
                core::ptr::write_bytes(dma_va, 0, BDL_ENTRIES * SLOT_BYTES);
            }

            // Cold reset AC97 link & mixer, set master/PCM volume to 0 dB, 48 kHz stereo.
            outl(nabmbar + AC97_GLOB_CNT, 0x02);
            outw(nambar + AC97_MIXER_RESET, 0x0000);
            outw(nambar + AC97_MASTER_VOL, 0x0000);
            outw(nambar + AC97_PCM_OUT_VOL, 0x0000);
            outw(nambar + AC97_FRONT_DAC_RATE, 48000);

            // Reset PCM Out channel and program BDL base physical address.
            outb(nabmbar + AC97_PO_CR, AC97_CR_RR);
            for _ in 0..10_000 {
                if (inb(nabmbar + AC97_PO_CR) & AC97_CR_RR) == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
            outw(nabmbar + AC97_PO_SR, 0x1C); // clear status bits
            outl(nabmbar + AC97_PO_BDBAR, bdl_pa as u32);

            let mut st = HOST_AUDIO.lock();
            st.backend = hv_abi::AUDIO_BACKEND_AC97;
            st.ac97 = Some(Ac97Hw {
                bus,
                dev,
                rev,
                nambar,
                nabmbar,
                bdl_va,
                bdl_pa: bdl_pa as u32,
                dma_va,
                dma_pa: dma_pa as u32,
                next_slot: 0,
                running: false,
                preroll_bytes: 0,
                active_dom: hv_abi::FOCUS_NONE,
            });
            drop(st);
            arch_x86_64::serial_println!(
                "[host-audio] ac97 {:02x}:{:02x}.0 nambar={:#x} nabmbar={:#x} rate=48000 ch=2",
                bus,
                dev,
                nambar,
                nabmbar
            );
            return;
        }
    }

    if hda_count > 0
        && let Some(hw) = crate::hda::init_first(hhdm)
    {
        let info = hw.info();
        let mut st = HOST_AUDIO.lock();
        st.backend = hv_abi::AUDIO_BACKEND_HDA;
        st.hda = Some(hw);
        drop(st);
        arch_x86_64::serial_println!(
            "[host-audio] backend=hda {:02x}:{:02x}.{} vid:did={:04x}:{:04x} codec={} dac={} pin={} rate=48000 ch=2",
            info.pci.bus,
            info.pci.dev,
            info.pci.func,
            info.pci.vendor,
            info.pci.device,
            info.codec_addr,
            info.dac_nid,
            info.pin_nid
        );
        return;
    }

    arch_x86_64::serial_println!("[host-audio] null-sink (no PCI audio controller)");
}

/// Reset cumulative host audio sink counters (used at the start of `vm-snd-alsa-test`).
pub fn reset_stats() {
    let mut st = HOST_AUDIO.lock();
    st.focused_bytes = 0;
    st.focused_nonzero = 0;
    st.muted_bg_bytes = 0;
    st.muted_bg_samples = 0;
    st.dma_submits = 0;
    let muted = st.mixer.muted;
    st.mixer = virtio_modern::audio::Mixer::new();
    st.mixer.muted = muted;
}

/// Card 45.1: desktop audio mixer control (`AUDIO_MIX_OP = 16`).
/// `op`: 0 = query, 1 = set mute (`arg` = 0/1), 2 = toggle mute. Returns the mute state (0/1).
pub fn mix_op(op: u64, arg: u64) -> u32 {
    let mut st = HOST_AUDIO.lock();
    match op {
        hv_abi::AUDIO_MIX_OP_SET_MUTE => {
            st.mixer.muted = arg != 0;
        }
        hv_abi::AUDIO_MIX_OP_TOGGLE_MUTE => {
            st.mixer.muted = !st.mixer.muted;
        }
        _ => {}
    }
    u32::from(st.mixer.muted)
}

/// Card 45.1: snapshot the desktop audio mixer state for `dom0`.
pub fn mix_stats() -> hv_abi::AudioMixerStats {
    let st = HOST_AUDIO.lock();
    let m = st.mixer.stats();
    hv_abi::AudioMixerStats {
        focused_dom: m.focused_dom,
        muted: m.muted,
        active_tabs: m.active_tabs,
        stream_active: m.stream_active,
        frames_played: m.frames_played,
        muted_bytes: m.muted_bytes,
    }
}

/// True while the global audio mixer is muted (card 45.1).
pub fn is_muted() -> bool {
    HOST_AUDIO.lock().mixer.muted
}

/// Immediately halt active host audio DMA (AC97 or HDA) and zero all BDL DMA buffers.
pub fn stop() {
    let mut st = HOST_AUDIO.lock();
    if let Some(hw) = st.ac97.as_mut() {
        hw.stop_and_zero();
        hw.active_dom = hv_abi::FOCUS_NONE;
    }
    if let Some(hw) = st.hda.as_mut() {
        hw.stop_and_zero();
        hw.active_dom = hv_abi::FOCUS_NONE;
    }
}

/// Halt host audio DMA and zero all BDL DMA buffers if `dom_id` currently owns playback.
pub fn stop_for_dom(dom_id: u32) {
    let mut st = HOST_AUDIO.lock();
    if let Some(hw) = st.ac97.as_mut()
        && hw.active_dom == dom_id
    {
        hw.stop_and_zero();
        hw.active_dom = hv_abi::FOCUS_NONE;
    }
    if let Some(hw) = st.hda.as_mut()
        && hw.active_dom == dom_id
    {
        hw.stop_and_zero();
        hw.active_dom = hv_abi::FOCUS_NONE;
    }
}

/// Snapshot detailed host audio status (`AUDIO_MIX_OP_STATUS = 3`) including active backend,
/// detected class `0x040300` PCI HDA controllers, codec/route NIDs, `LPIB`, and counters.
pub fn detailed_status() -> hv_abi::HostAudioStatus {
    let (pci_devs, pci_count) = crate::hda::pci_devs();
    let st = HOST_AUDIO.lock();
    let mut out = hv_abi::HostAudioStatus {
        backend: st.backend,
        lpib: 0,
        vendor: 0,
        device: 0,
        bus: 0,
        dev: 0,
        func: 0,
        rev: 0,
        codec_addr: 0xFF,
        dac_nid: 0,
        pin_nid: 0,
        pin_dev: 0xFF,
        routes: 0,
        running: 0,
        muted: u8::from(st.mixer.muted),
        pci_count: pci_count as u8,
        frames_submitted: st.focused_bytes / 4,
        focused_bytes: st.focused_bytes,
        muted_bg_bytes: st.muted_bg_bytes,
        corb_err: 0,
        dma_submits: st.dma_submits,
        codec_id: 0,
        stream_fmt: virtio_modern::hda::FMT_48KHZ_16BIT_STEREO,
        _pad: 0,
        pci_devs,
    };
    if let Some(hw) = st.ac97.as_ref() {
        out.vendor = INTEL_VENDOR;
        out.device = DEV_AC97;
        out.bus = hw.bus;
        out.dev = hw.dev;
        out.func = 0;
        out.rev = hw.rev;
        out.running = u8::from(hw.running);
        let civ = (inb(hw.nabmbar + AC97_PO_CIV) as u32) % (BDL_ENTRIES as u32);
        out.lpib = civ * (SLOT_BYTES as u32);
    } else if let Some(hw) = st.hda.as_ref() {
        let info = hw.info();
        out.vendor = info.pci.vendor;
        out.device = info.pci.device;
        out.bus = info.pci.bus;
        out.dev = info.pci.dev;
        out.func = info.pci.func;
        out.rev = info.pci.rev;
        out.codec_addr = info.codec_addr;
        out.codec_id = info.codec_id;
        out.dac_nid = info.dac_nid;
        out.pin_nid = info.pin_nid;
        out.pin_dev = info.pin_dev;
        out.routes = info.routes;
        out.running = u8::from(info.running);
        out.lpib = info.lpib;
        out.corb_err = info.corb_err;
    }
    out
}

/// Submit S16_LE stereo 48 kHz PCM bytes from the focused domain to the host audio sink.
pub fn submit_pcm(data: &[u8]) {
    if data.is_empty() {
        return;
    }
    let mut nonzero = 0u64;
    let mut i = 0usize;
    while i + 1 < data.len() {
        if i16::from_le_bytes([data[i], data[i + 1]]) != 0 {
            nonzero += 1;
        }
        i += 2;
    }
    let mut st = HOST_AUDIO.lock();
    st.focused_bytes += data.len() as u64;
    st.focused_nonzero += nonzero;

    let mut submits = 0u64;
    if let Some(hw) = st.ac97.as_mut() {
        let mut off = 0usize;
        while off < data.len() {
            let chunk = (data.len() - off).min(SLOT_BYTES);
            // Align to 4-byte stereo S16_LE frame boundary (fall back to 2-byte sample if < 4).
            let copy_len = if chunk >= 4 { chunk & !3 } else { chunk & !1 };
            if copy_len == 0 {
                break;
            }
            hw.push_slot(&data[off..off + copy_len]);
            if hw.running {
                outb(hw.nabmbar + AC97_PO_CR, AC97_CR_RPBM);
            } else {
                hw.preroll_bytes += copy_len;
                if hw.preroll_bytes >= PREROLL_BYTES {
                    hw.running = true;
                    outb(hw.nabmbar + AC97_PO_CR, AC97_CR_RPBM);
                }
            }
            submits += 1;
            off += copy_len;
        }
    } else if let Some(hw) = st.hda.as_mut() {
        submits = hw.submit_pcm(data);
    } else {
        submits = 1;
    }
    st.dma_submits += submits;
}

/// Silently discard PCM bytes drained from an unfocused background domain so background tabs
/// never leak audio to the host sink.
pub fn discard_bg_pcm(data: &[u8]) {
    if data.is_empty() {
        return;
    }
    let mut st = HOST_AUDIO.lock();
    st.muted_bg_bytes += data.len() as u64;
    st.muted_bg_samples += (data.len() / 2) as u64;
}

/// Snapshot host audio sink statistics for `dom0`.
pub fn stats(focused_dom: u32) -> hv_abi::HostAudioStats {
    let st = HOST_AUDIO.lock();
    hv_abi::HostAudioStats {
        focused_bytes: st.focused_bytes,
        focused_nonzero: st.focused_nonzero,
        muted_bg_bytes: st.muted_bg_bytes,
        muted_bg_samples: st.muted_bg_samples,
        dma_submits: st.dma_submits,
        backend: st.backend,
        focused_dom,
    }
}

/// Focus-gated audio pump: drains `VirtioSnd` PCM ring buffers across all domains in `doms`,
/// routing **only** `focused_dom_id` to the host audio sink and silently discarding all other
/// domains' PCM samples. Stops and zero-fills AC97 immediately when the focused domain changes,
/// the global mixer is muted (card 45.1), or the focused domain has no active stream, and pads
/// silence if an active stream briefly underruns.
pub fn host_audio_pump(doms: &mut [crate::domain::Domain], focused_dom_id: u32) {
    let muted = {
        let mut st = HOST_AUDIO.lock();
        // Refresh the mixer's per-tab table from live domain state (attached + running stream),
        // and apply the focus change to the AC97 sink.
        st.mixer.focused_dom = focused_dom_id;
        for d in doms.iter() {
            let attached = d.virtio.snd.is_enabled();
            let running = d.virtio.snd.is_running();
            st.mixer.upsert_tab(d.id, attached, running);
        }
        let muted = st.mixer.muted;
        if let Some(hw) = st.ac97.as_mut()
            && (hw.active_dom != focused_dom_id || muted)
        {
            hw.stop_and_zero();
            hw.active_dom = if muted {
                hv_abi::FOCUS_NONE
            } else {
                focused_dom_id
            };
        }
        if let Some(hw) = st.hda.as_mut()
            && (hw.active_dom != focused_dom_id || muted)
        {
            hw.stop_and_zero();
            hw.active_dom = if muted {
                hv_abi::FOCUS_NONE
            } else {
                focused_dom_id
            };
        }
        muted
    };
    let mut buf = [0u8; 4096];
    let mut focused_active = false;
    let mut focused_drained = 0usize;
    for d in doms.iter_mut() {
        let is_focused = d.id == focused_dom_id;
        if is_focused && d.virtio.snd.is_running() {
            focused_active = true;
        }
        for _ in 0..32 {
            let n = d.virtio.snd.drain_pcm(&mut buf);
            if n == 0 {
                break;
            }
            // Stereo S16_LE = 4 bytes per frame.
            let frames = (n / 4) as u32;
            let routed_host = {
                let mut st = HOST_AUDIO.lock();
                let routed = !muted && is_focused;
                let _ = st.mixer.submit(d.id, frames, n as u32);
                routed
            };
            if routed_host {
                focused_drained += n;
                submit_pcm(&buf[..n]);
            } else if is_focused {
                // Muted focused tab: count as muted (not background) bytes but halt DMA.
                let mut st = HOST_AUDIO.lock();
                st.muted_bg_bytes += n as u64;
                st.muted_bg_samples += (n / 2) as u64;
            } else {
                discard_bg_pcm(&buf[..n]);
            }
        }
    }
    let mut st = HOST_AUDIO.lock();
    if let Some(hw) = st.ac97.as_mut() {
        if muted || (!focused_active && focused_drained == 0) {
            hw.stop_and_zero();
        } else if focused_active && focused_drained == 0 {
            hw.pad_silence_if_underrun();
        }
    }
    if let Some(hw) = st.hda.as_mut() {
        if muted || (!focused_active && focused_drained == 0) {
            hw.stop_and_zero();
        } else if focused_active && focused_drained == 0 {
            hw.pad_silence_if_underrun();
        }
    }
}
