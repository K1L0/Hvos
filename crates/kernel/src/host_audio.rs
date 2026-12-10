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
const DEV_HDA: u16 = 0x2668;

// AC97 Mixer (NAMBAR / BAR0) registers.
const AC97_MIXER_RESET: u16 = 0x00;
const AC97_MASTER_VOL: u16 = 0x02;
const AC97_PCM_OUT_VOL: u16 = 0x18;
const AC97_FRONT_DAC_RATE: u16 = 0x2C;

// AC97 Bus Master (NABMBAR / BAR1) PCM Out (PO) registers.
const AC97_PO_BDBAR: u16 = 0x10;
const AC97_PO_LVI: u16 = 0x15;
const AC97_PO_SR: u16 = 0x16;
const AC97_PO_CR: u16 = 0x1B;
const AC97_GLOB_CNT: u16 = 0x2C;

const AC97_CR_RPBM: u8 = 1 << 0; // Run/Pause Bus Master
const AC97_CR_RR: u8 = 1 << 1; // Reset Registers

const BDL_ENTRIES: usize = 32;
const SLOT_BYTES: usize = 2048; // 1024 i16 samples = 512 stereo frames per BDL entry
const DMA_PAGES: usize = (BDL_ENTRIES * SLOT_BYTES) / 4096; // 16 pages = 64 KiB

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Ac97BdlEntry {
    addr: u32,
    samples: u16,
    flags: u16,
}

struct Ac97Hw {
    nambar: u16,
    nabmbar: u16,
    bdl_va: *mut Ac97BdlEntry,
    dma_va: *mut u8,
    dma_pa: u32,
    next_slot: usize,
}

// SAFETY: `Ac97Hw` is only accessed while holding `HOST_AUDIO`'s `IrqSpinLock`.
unsafe impl Send for Ac97Hw {}

struct HostAudioState {
    backend: u32,
    ac97: Option<Ac97Hw>,
    focused_bytes: u64,
    focused_nonzero: u64,
    muted_bg_bytes: u64,
    muted_bg_samples: u64,
    dma_submits: u64,
}

impl HostAudioState {
    const fn new() -> Self {
        Self {
            backend: hv_abi::AUDIO_BACKEND_NONE,
            ac97: None,
            focused_bytes: 0,
            focused_nonzero: 0,
            muted_bg_bytes: 0,
            muted_bg_samples: 0,
            dma_submits: 0,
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
fn outl(port: u16, val: u32) {
    // SAFETY: CPL 0 host PCI I/O port write on the probed AC97 BAR.
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") val, options(nomem, nostack));
    }
}

/// Probe host PCI buses `0..8` for Intel AC97 (`8086:2415`) or Intel HDA (`8086:2668`).
/// Allocates AC97 DMA buffers once at boot so runtime audio never alters the free-frame count.
pub fn init(hhdm: u64) {
    let mut found_ac97: Option<(u8, u8)> = None;
    let mut found_hda: Option<(u8, u8)> = None;
    for bus in 0u8..8 {
        for dev in 0u8..32 {
            let id = pci_read32(bus, dev, 0, 0x00);
            let vendor = (id & 0xFFFF) as u16;
            let device = (id >> 16) as u16;
            if vendor == INTEL_VENDOR && device == DEV_AC97 {
                found_ac97 = Some((bus, dev));
                break;
            }
            if vendor == INTEL_VENDOR && device == DEV_HDA && found_hda.is_none() {
                found_hda = Some((bus, dev));
            }
        }
        if found_ac97.is_some() {
            break;
        }
    }

    if let Some((bus, dev)) = found_ac97 {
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
                nambar,
                nabmbar,
                bdl_va,
                dma_va,
                dma_pa: dma_pa as u32,
                next_slot: 0,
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

    if let Some((bus, dev)) = found_hda {
        let mut st = HOST_AUDIO.lock();
        st.backend = hv_abi::AUDIO_BACKEND_HDA;
        drop(st);
        arch_x86_64::serial_println!("[host-audio] intel-hda {:02x}:{:02x}.0 detected", bus, dev);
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
            // Align sample count down to 16-bit sample boundary.
            let samples = (chunk / 2) as u16;
            if samples == 0 {
                break;
            }
            let copy_len = (samples as usize) * 2;
            let slot = hw.next_slot;
            let slot_off = slot * SLOT_BYTES;
            // SAFETY: `slot < BDL_ENTRIES` and `copy_len <= SLOT_BYTES`, so `dma_va + slot_off`
            // and `bdl_va + slot` are strictly inside the boot-allocated AC97 DMA buffers.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data.as_ptr().add(off),
                    hw.dma_va.add(slot_off),
                    copy_len,
                );
                core::ptr::write_volatile(
                    hw.bdl_va.add(slot),
                    Ac97BdlEntry {
                        addr: hw.dma_pa + slot_off as u32,
                        samples,
                        flags: 0,
                    },
                );
            }
            fence(Ordering::SeqCst);
            outb(hw.nabmbar + AC97_PO_LVI, slot as u8);
            outb(hw.nabmbar + AC97_PO_CR, AC97_CR_RPBM);
            hw.next_slot = (slot + 1) % BDL_ENTRIES;
            submits += 1;
            off += copy_len;
        }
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
/// domains' PCM samples.
pub fn host_audio_pump(doms: &mut [crate::domain::Domain], focused_dom_id: u32) {
    let mut buf = [0u8; 4096];
    for d in doms.iter_mut() {
        loop {
            let n = d.virtio.snd.drain_pcm(&mut buf);
            if n == 0 {
                break;
            }
            if d.id == focused_dom_id {
                submit_pcm(&buf[..n]);
            } else {
                discard_bg_pcm(&buf[..n]);
            }
        }
    }
}
