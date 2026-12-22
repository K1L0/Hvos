//! Host xAPIC local APIC timer (card 6.0).
//!
//! Registers are accessed through the HHDM at `hhdm + 0xFEE0_0000`. The timer
//! runs in periodic mode on vector [`TIMER_VECTOR`]; the IDT handler counts
//! ticks and sends EOI. Guests are preempted by the resulting physical
//! interrupt (`VMEXIT_INTR`), see `sched.rs` in the kernel crate.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crate::cpu::{rdmsr, wrmsr};

/// IDT vector used by the LAPIC timer.
pub const TIMER_VECTOR: u8 = 0x20;
/// IDT vector used to wake an idle AP via fixed IPI.
pub const WAKEUP_VECTOR: u8 = 0x21;
/// Spurious interrupt vector.
pub const SPURIOUS_VECTOR: u8 = 0xFF;
/// Periodic timer initial count (divide by 16).
pub const INITIAL_COUNT: u32 = 1_000_000;

const IA32_APIC_BASE: u32 = 0x1B;
const APIC_GLOBAL_ENABLE: u64 = 1 << 11;
const APIC_PHYS: u64 = 0xFEE0_0000;

const REG_ID: usize = 0x020;
const REG_EOI: usize = 0x0B0;
const REG_SVR: usize = 0x0F0;
const REG_ICR_LO: usize = 0x300;
const REG_ICR_HI: usize = 0x310;
const REG_LVT_TIMER: usize = 0x320;
const REG_TIMER_INIT: usize = 0x380;
const REG_TIMER_CURR: usize = 0x390;
const REG_TIMER_DIV: usize = 0x3E0;

const ICR_DELIVERY_PENDING: u32 = 1 << 12;
const ICR_FIXED_ASSERT: u32 = 0x0000_4000;
const ICR_INIT_ASSERT: u32 = 0x0000_4500;
const ICR_SIPI_ASSERT: u32 = 0x0000_4600;

const LVT_MASKED: u32 = 1 << 16;
const LVT_PERIODIC: u32 = 1 << 17;

static TICKS: AtomicU32 = AtomicU32::new(0);
static BASE: AtomicU64 = AtomicU64::new(0);
/// Calibrated LAPIC timer initial count (div 16) for a ~500 us preemption tick while running
/// real Linux guests. Defaults to `INITIAL_COUNT / 32` (exact 500 us on QEMU KVM's 1 GHz APIC
/// bus; calibrated down to ~3,125 on bare-metal 100 MHz AM5/Zen 4 APIC buses so slices stay ~8 ms).
static FAST_INITIAL_COUNT: AtomicU32 = AtomicU32::new(INITIAL_COUNT / 32);

fn read(hhdm: u64, reg: usize) -> u32 {
    let p = (hhdm + APIC_PHYS + reg as u64) as *const u32;
    // SAFETY: the xAPIC MMIO page at physical 0xFEE00000 is mapped through the HHDM;
    // `reg` is a 16-byte aligned register offset within the page.
    unsafe { core::ptr::read_volatile(p) }
}

fn write(hhdm: u64, reg: usize, v: u32) {
    let p = (hhdm + APIC_PHYS + reg as u64) as *mut u32;
    // SAFETY: the xAPIC MMIO page at physical 0xFEE00000 is covered by the
    // bootloader's HHDM; `reg` is a 16-byte aligned register offset within the
    // page, so the 32-bit volatile access is aligned and in bounds.
    unsafe { core::ptr::write_volatile(p, v) };
}

/// Enable this CPU's xAPIC (global enable + SVR) without starting the periodic timer.
pub fn enable_apic(hhdm: u64) {
    map_mmio(hhdm);
    BASE.store(hhdm, Ordering::Relaxed);
    // SAFETY: IA32_APIC_BASE (0x1B) exists on every x86-64 CPU with an APIC.
    unsafe {
        let v = rdmsr(IA32_APIC_BASE);
        wrmsr(IA32_APIC_BASE, v | APIC_GLOBAL_ENABLE);
    }
    write(hhdm, REG_SVR, 0x100 | SPURIOUS_VECTOR as u32);
}

/// Read the calling CPU's 8-bit xAPIC ID.
pub fn id(hhdm: u64) -> u8 {
    (read(hhdm, REG_ID) >> 24) as u8
}

fn wait_icr_idle(hhdm: u64) {
    for _ in 0..1_000_000 {
        if read(hhdm, REG_ICR_LO) & ICR_DELIVERY_PENDING == 0 {
            break;
        }
        core::hint::spin_loop();
    }
}

/// Send an INIT IPI to target `apic_id`.
pub fn send_init(hhdm: u64, apic_id: u8) {
    wait_icr_idle(hhdm);
    write(hhdm, REG_ICR_HI, (apic_id as u32) << 24);
    write(hhdm, REG_ICR_LO, ICR_INIT_ASSERT);
    wait_icr_idle(hhdm);
}

/// Send a Startup IPI (SIPI) to target `apic_id` starting at real-mode page `vector << 12`.
pub fn send_sipi(hhdm: u64, apic_id: u8, vector: u8) {
    wait_icr_idle(hhdm);
    write(hhdm, REG_ICR_HI, (apic_id as u32) << 24);
    write(hhdm, REG_ICR_LO, ICR_SIPI_ASSERT | (vector as u32));
    wait_icr_idle(hhdm);
}

/// Send a fixed-delivery IPI with IDT `vector` to target `apic_id`.
pub fn send_ipi(hhdm: u64, apic_id: u8, vector: u8) {
    wait_icr_idle(hhdm);
    write(hhdm, REG_ICR_HI, (apic_id as u32) << 24);
    write(hhdm, REG_ICR_LO, ICR_FIXED_ASSERT | (vector as u32));
    wait_icr_idle(hhdm);
}

/// Start the calling CPU's periodic LAPIC timer without resetting global `TICKS`.
pub fn start_timer(hhdm: u64) {
    enable_apic(hhdm);
    write(hhdm, REG_TIMER_DIV, 0x3);
    write(hhdm, REG_LVT_TIMER, LVT_PERIODIC | TIMER_VECTOR as u32);
    write(hhdm, REG_TIMER_INIT, INITIAL_COUNT);
}

/// Enable the xAPIC and start the periodic timer on [`TIMER_VECTOR`].
pub fn init(hhdm: u64) {
    map_mmio(hhdm);
    BASE.store(hhdm, Ordering::Relaxed);
    TICKS.store(0, Ordering::Relaxed);
    // SAFETY: IA32_APIC_BASE (0x1B) exists on every x86-64 CPU with an APIC;
    // we only set the global-enable bit and keep the rest of the value.
    unsafe {
        let v = rdmsr(IA32_APIC_BASE);
        wrmsr(IA32_APIC_BASE, v | APIC_GLOBAL_ENABLE);
    }
    write(hhdm, REG_SVR, 0x100 | SPURIOUS_VECTOR as u32);
    write(hhdm, REG_TIMER_DIV, 0x3);
    write(hhdm, REG_LVT_TIMER, LVT_PERIODIC | TIMER_VECTOR as u32);
    write(hhdm, REG_TIMER_INIT, INITIAL_COUNT);
}

/// Change the periodic timer's initial count (takes effect at the next reload).
pub fn set_initial_count(count: u32) {
    write(BASE.load(Ordering::Relaxed), REG_TIMER_INIT, count);
}

/// Calibrated LAPIC initial count (div 16) for a ~500 us host preemption tick.
pub fn fast_initial_count() -> u32 {
    FAST_INITIAL_COUNT.load(Ordering::Relaxed)
}

/// Measure this host's LAPIC timer bus clock against the calibrated host TSC (`tsc_khz`) over
/// 2 ms (masked one-shot, div 16) and store the ~500 us preemption tick count.
///
/// Ensures bare-metal 100 MHz APIC buses (e.g. AMD Ryzen 7900X) use the same ~500 us guest
/// preemption cadence as QEMU KVM's 1 GHz virtual LAPIC instead of stalling 10x longer per slice.
pub fn calibrate_fast_count(hhdm: u64, tsc_khz: u32) -> u32 {
    if tsc_khz < 100_000 {
        return fast_initial_count();
    }
    enable_apic(hhdm);
    write(hhdm, REG_LVT_TIMER, LVT_MASKED | TIMER_VECTOR as u32);
    write(hhdm, REG_TIMER_DIV, 0x3);
    write(hhdm, REG_TIMER_INIT, 0xFFFF_FFFF);

    let wait_cycles = u64::from(tsc_khz).saturating_mul(2);
    // SAFETY: RDTSC is unprivileged and side-effect free at CPL 0.
    let start = unsafe { core::arch::x86_64::_rdtsc() };
    loop {
        // SAFETY: as above.
        let now = unsafe { core::arch::x86_64::_rdtsc() };
        if now.wrapping_sub(start) >= wait_cycles {
            break;
        }
        core::hint::spin_loop();
    }
    let curr = read(hhdm, REG_TIMER_CURR);
    write(hhdm, REG_TIMER_INIT, 0);

    let elapsed = 0xFFFF_FFFFu32.saturating_sub(curr);
    let count = if elapsed >= 2_000 {
        (elapsed / 4).clamp(1_000, INITIAL_COUNT / 8)
    } else {
        INITIAL_COUNT / 32
    };
    FAST_INITIAL_COUNT.store(count, Ordering::Relaxed);
    crate::serial_println!(
        "[lapic] timer cal: {} counts/2ms -> fast={} (~500us)",
        elapsed,
        count
    );
    count
}

/// Stop the timer (mask the LVT entry and zero the initial count).
pub fn stop(hhdm: u64) {
    write(hhdm, REG_LVT_TIMER, LVT_MASKED | TIMER_VECTOR as u32);
    write(hhdm, REG_TIMER_INIT, 0);
}

/// Signal end-of-interrupt.
pub fn eoi(hhdm: u64) {
    write(hhdm, REG_EOI, 0);
}

/// Timer ticks serviced since the last [`init`].
pub fn ticks() -> u32 {
    TICKS.load(Ordering::Relaxed)
}

/// Called from the IDT timer handler: count the tick and send EOI.
pub(crate) fn on_tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
    eoi(BASE.load(Ordering::Relaxed));
}

/// Called from the IDT wakeup IPI handler: send EOI.
pub(crate) fn on_wakeup() {
    eoi(BASE.load(Ordering::Relaxed));
}

/// Make sure `hhdm + 0xFEE0_0000` is mapped. Limine's HHDM only covers memory-map
/// ranges, so the APIC page is usually absent: add a 2 MiB uncached mapping in the
/// (already present) page directory. Only the L2 entry is filled in; if an upper
/// level is missing we give up and let the first access fault visibly.
pub fn map_mmio(hhdm: u64) {
    const P: u64 = 1;
    const RW: u64 = 1 << 1;
    const PWT: u64 = 1 << 3;
    const PCD: u64 = 1 << 4;
    const PS: u64 = 1 << 7;
    const NX: u64 = 1 << 63;
    const ADDR: u64 = 0x000F_FFFF_FFFF_F000;
    let va = hhdm + APIC_PHYS;
    // SAFETY: CR3 read is side-effect free at CPL 0.
    let mut t = unsafe { crate::cpu::read_cr3() } & ADDR;
    for sh in [39u32, 30] {
        let idx = (va >> sh) & 0x1FF;
        // SAFETY: page-table frames are reachable through the HHDM and 8-byte aligned.
        let e = unsafe { core::ptr::read_volatile((hhdm + t + idx * 8) as *const u64) };
        if e & P == 0 {
            return;
        }
        if e & PS != 0 {
            return; // already covered by a 1 GiB mapping
        }
        t = e & ADDR;
    }
    let idx = (va >> 21) & 0x1FF;
    let pde = (hhdm + t + idx * 8) as *mut u64;
    // SAFETY: `pde` points into the live page directory reached above. Installing a
    // present entry for a previously unmapped 2 MiB range cannot affect other mappings.
    unsafe {
        if core::ptr::read_volatile(pde) & P == 0 {
            core::ptr::write_volatile(pde, (APIC_PHYS & !0x1F_FFFF) | P | RW | PWT | PCD | PS | NX);
            core::arch::asm!("invlpg [{}]", in(reg) va, options(nostack));
        }
    }
}
