//! Cooperative round-robin scheduler over domains, in id order.

use crate::domain::{Domain, Status};
use crate::hypercall::{self, Outcome};

const MAX_DOMAINS: usize = 8;

static NR_DOMAINS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Number of live (not died) domains seen by the most recent scheduler run.
pub fn nr_domains() -> u32 {
    NR_DOMAINS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Start this CPU's host LAPIC timer (nested calls on the same CPU share one running timer).
fn timer_start(hhdm: u64) {
    use core::sync::atomic::Ordering::Relaxed;
    let cpu = crate::smp::current_cpu();
    if cpu.timer_depth.fetch_add(1, Relaxed) == 0 {
        if cpu.cpu_id == 0 {
            arch_x86_64::lapic::init(hhdm);
        } else {
            arch_x86_64::lapic::start_timer(hhdm);
        }
        cpu.fast_host_tick.store(false, Relaxed);
    }
}

/// Stop this CPU's host LAPIC timer once the outermost scheduler loop ends.
fn timer_stop(hhdm: u64) {
    use core::sync::atomic::Ordering::Relaxed;
    let cpu = crate::smp::current_cpu();
    if cpu.timer_depth.fetch_sub(1, Relaxed) == 1 {
        arch_x86_64::lapic::stop(hhdm);
    }
}

/// Run until every domain has finished or died.
pub fn run(hhdm: u64, doms: &mut [Domain]) {
    run_selected(hhdm, doms, None);
}

/// Run the `Ready` domains of `doms` (only the one with id `only`, if given)
/// until each has halted or died. Returns false when nothing was ready.
pub fn run_selected(hhdm: u64, doms: &mut [Domain], only: Option<u32>) -> bool {
    let mut alive = [false; MAX_DOMAINS];
    assert!(doms.len() <= MAX_DOMAINS);
    let mut started = false;
    for (i, d) in doms.iter().enumerate() {
        alive[i] = d.status == Status::Ready && only.is_none_or(|id| id == d.id);
        started |= alive[i];
    }
    NR_DOMAINS.store(
        doms.iter().filter(|d| d.status != Status::Died).count() as u32,
        core::sync::atomic::Ordering::Relaxed,
    );
    if !started {
        return false;
    }
    timer_start(hhdm);
    loop {
        let mut any = false;
        for (i, d) in doms.iter_mut().enumerate() {
            if !alive[i] {
                continue;
            }
            any = true;
            match run_until_switch(hhdm, d) {
                Outcome::Yield | Outcome::Resume => {}
                Outcome::Halt => {
                    d.state = hv_abi::DomState::Dying;
                    d.status = Status::Halted;
                    alive[i] = false;
                }
                Outcome::Fatal => {
                    arch_x86_64::serial_println!("[sched] d{} died: fatal exit", d.id);
                    d.state = hv_abi::DomState::Dying;
                    d.status = Status::Died;
                    alive[i] = false;
                }
            }
        }
        if !any {
            break;
        }
    }
    timer_stop(hhdm);
    arch_x86_64::serial_println!("[hvos] scheduler: all domains finished");
    true
}

/// Switch this CPU's periodic LAPIC timer to the calibrated ~500 us preemption tick while
/// executing a real Linux guest (PIT ch0 or vLAPIC enabled).
#[inline]
fn ensure_fast_host_tick() {
    use core::sync::atomic::Ordering::Relaxed;
    let cpu = crate::smp::current_cpu();
    if !cpu.fast_host_tick.swap(true, Relaxed) {
        arch_x86_64::lapic::set_initial_count(arch_x86_64::lapic::fast_initial_count());
    }
}

/// Run one domain to completion (yields just continue it); records `Halted` or `Died`.
/// With `max_preempts = Some(n)`, give up after `n` timer-preempted slices and leave the
/// domain `Ready` (returns false); otherwise returns true once it halted or died.
pub(crate) fn run_to_end(hhdm: u64, d: &mut Domain, max_preempts: Option<u32>) -> bool {
    use core::sync::atomic::Ordering::Relaxed;
    timer_start(hhdm);
    if d.pit.ch0_running() || d.vlapic.is_enabled() {
        ensure_fast_host_tick();
    }
    let mut preempts = 0u32;
    let cpu = crate::smp::current_cpu();
    let finished = loop {
        cpu.preempted.store(false, Relaxed);
        if d.nr_vcpus <= 1 {
            match run_until_switch(hhdm, d) {
                Outcome::Yield => {
                    cpu.preempted.store(false, Relaxed);
                    preempts += 1;
                    if max_preempts.is_some_and(|m| preempts >= m) {
                        break false;
                    }
                }
                Outcome::Resume => {
                    if cpu.preempted.swap(false, Relaxed) {
                        preempts += 1;
                        if max_preempts.is_some_and(|m| preempts >= m) {
                            break false;
                        }
                    }
                }
                Outcome::Halt => {
                    d.state = hv_abi::DomState::Dying;
                    d.status = Status::Halted;
                    d.log_exit_summary();
                    break true;
                }
                Outcome::Fatal => {
                    arch_x86_64::serial_println!("[sched] d{} died: fatal exit", d.id);
                    d.state = hv_abi::DomState::Dying;
                    d.status = Status::Died;
                    d.log_exit_summary();
                    break true;
                }
            }
        } else if d.has_parallel_ap_pins() {
            // Card 31.2 / 47.2: Parallel host execution — run BSP (`vcpu 0`) on its statically
            // pinned physical core while concurrently dispatching runnable AP vCPUs (`1..N-1`) to
            // their statically pinned cores (`ap.pinned_cpu > d.pinned_cpu`).
            use core::sync::atomic::Ordering::{Acquire, Release};
            d.ap_stop.store(false, Release);
            d.ap_fatal.store(false, Release);
            let dom_ptr = d as *mut Domain as usize;
            let res = loop {
                cpu.preempted.store(false, Relaxed);
                // Dispatch any AP that transitioned to `Runnable` (e.g. via SIPI).
                for ap_idx in 0..d.ap_vcpus.len() {
                    let should_dispatch = {
                        let _g = crate::domain::lock_dom(d.id);
                        d.ap_vcpus[ap_idx].state == crate::domain::VcpuState::Runnable
                            && !d.ap_vcpus[ap_idx].dispatched.load(Acquire)
                    };
                    if should_dispatch {
                        d.ap_vcpus[ap_idx].dispatched.store(true, Release);
                        d.ap_running_count.fetch_add(1, Release);
                        crate::smp::submit_ap_vcpu(
                            hhdm,
                            dom_ptr,
                            ap_idx,
                            d.ap_vcpus[ap_idx].pinned_cpu,
                        );
                    }
                }
                if d.ap_fatal.load(Acquire) {
                    arch_x86_64::serial_println!("[sched] d{} died: AP fatal exit", d.id);
                    d.set_exit_reason(format_args!("ap-fatal"));
                    d.state = hv_abi::DomState::Dying;
                    d.status = Status::Died;
                    d.log_exit_summary();
                    break true;
                }
                if d.bsp_state == crate::domain::VcpuState::Runnable {
                    match run_until_switch(hhdm, d) {
                        Outcome::Yield | Outcome::Resume => {}
                        Outcome::Halt => d.bsp_state = crate::domain::VcpuState::Halted,
                        Outcome::Fatal => {
                            arch_x86_64::serial_println!("[sched] d{} died: fatal exit", d.id);
                            d.state = hv_abi::DomState::Dying;
                            d.status = Status::Died;
                            d.log_exit_summary();
                            break true;
                        }
                    }
                } else {
                    core::hint::spin_loop();
                }
                let any_runnable = {
                    let _g = crate::domain::lock_dom(d.id);
                    d.bsp_state == crate::domain::VcpuState::Runnable
                        || d.ap_vcpus
                            .iter()
                            .any(|ap| ap.state == crate::domain::VcpuState::Runnable)
                };
                if !any_runnable {
                    d.state = hv_abi::DomState::Dying;
                    d.status = Status::Halted;
                    d.log_exit_summary();
                    break true;
                }
                if cpu.preempted.swap(false, Relaxed) {
                    preempts += 1;
                    if max_preempts.is_some_and(|m| preempts >= m) {
                        break false;
                    }
                }
            };
            // Cleanly stop all concurrently executing AP vCPUs before returning `Domain`.
            d.ap_stop.store(true, Release);
            for ap in &d.ap_vcpus {
                let host_apic = ap.host_apic_id.load(Acquire);
                if host_apic != u32::MAX {
                    crate::smp::kick_host_apic(hhdm, host_apic);
                }
            }
            let mut spins = 0u32;
            while d.ap_running_count.load(Acquire) != 0 {
                spins = spins.wrapping_add(1);
                if spins & 0xFFFF == 0 {
                    for ap in &d.ap_vcpus {
                        let host_apic = ap.host_apic_id.load(Acquire);
                        if host_apic != u32::MAX {
                            crate::smp::kick_host_apic(hhdm, host_apic);
                        }
                    }
                }
                core::hint::spin_loop();
            }
            for ap in &d.ap_vcpus {
                ap.dispatched.store(false, Release);
                ap.host_apic_id.store(u32::MAX, Release);
            }
            break res;
        } else {
            // Single-core fallback (`-smp 1`): round-robin across BSP and runnable APs.
            let mut any_ran = false;
            let mut fatal = false;
            if d.bsp_state == crate::domain::VcpuState::Runnable {
                any_ran = true;
                match run_until_switch(hhdm, d) {
                    Outcome::Yield | Outcome::Resume => {}
                    Outcome::Halt => d.bsp_state = crate::domain::VcpuState::Halted,
                    Outcome::Fatal => fatal = true,
                }
            }
            if !fatal {
                let ap_count = d.ap_vcpus.len();
                for ap_idx in 0..ap_count {
                    if d.ap_vcpus[ap_idx].state != crate::domain::VcpuState::Runnable {
                        continue;
                    }
                    any_ran = true;
                    d.swap_active_vcpu(ap_idx);
                    let o = run_until_switch(hhdm, d);
                    if matches!(o, Outcome::Halt) {
                        d.bsp_state = crate::domain::VcpuState::Halted;
                    } else if matches!(o, Outcome::Fatal) {
                        fatal = true;
                    }
                    d.swap_active_vcpu(ap_idx);
                    if fatal {
                        break;
                    }
                }
            }
            if fatal {
                arch_x86_64::serial_println!("[sched] d{} died: fatal exit", d.id);
                d.state = hv_abi::DomState::Dying;
                d.status = Status::Died;
                break true;
            }
            let any_runnable = d.bsp_state == crate::domain::VcpuState::Runnable
                || d.ap_vcpus
                    .iter()
                    .any(|ap| ap.state == crate::domain::VcpuState::Runnable);
            if !any_runnable || !any_ran {
                d.state = hv_abi::DomState::Dying;
                d.status = Status::Halted;
                break true;
            }
            if cpu.preempted.swap(false, Relaxed) {
                preempts += 1;
                if max_preempts.is_some_and(|m| preempts >= m) {
                    break false;
                }
            }
        }
    };
    timer_stop(hhdm);
    finished
}

/// Round-robin over every `Ready` domain, one slice each, until domain `watch` is no longer
/// `Ready` or `max_slices` slices were spent. Returns the slices used.
#[cfg(feature = "selftest-preempt")]
pub(crate) fn run_rr(hhdm: u64, doms: &mut [Domain], watch: u32, max_slices: u32) -> u32 {
    timer_start(hhdm);
    let mut slices = 0u32;
    'outer: while slices < max_slices {
        for d in doms.iter_mut() {
            if d.status != Status::Ready {
                continue;
            }
            slices += 1;
            match run_until_switch(hhdm, d) {
                Outcome::Yield | Outcome::Resume => {}
                Outcome::Halt => d.status = Status::Halted,
                Outcome::Fatal => d.status = Status::Died,
            }
            if (d.id == watch && d.status != Status::Ready) || slices >= max_slices {
                break 'outer;
            }
        }
    }
    timer_stop(hhdm);
    slices
}

/// Run one domain for a single scheduling slice (until it yields, is preempted, halts or dies).
#[cfg(feature = "selftest-lapic")]
pub(crate) fn run_slice(hhdm: u64, d: &mut Domain) -> Outcome {
    run_until_switch(hhdm, d)
}

/// Raise legacy IRQ 0 (PIT channel 0 tick) once the guest has programmed channel 0. It is routed
/// through the IOAPIC (GSI 2, the usual timer override) when unmasked, else through the 8259A.
fn pit0_tick(hhdm: u64, d: &mut Domain) {
    if !d.pit.ch0_running() {
        return;
    }
    // The default host tick is slower than a Linux guest's HZ; switch to the calibrated ~500 us
    // tick while a guest runs its system tick (the next `lapic::init` restores the default).
    ensure_fast_host_tick();
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    let now = unsafe { core::arch::x86_64::_rdtsc() };
    let period = d.pit.ch0_period_tsc().max(1);
    let last = d.pit.ch0_last_tsc;
    if last == 0 {
        d.pit.ch0_last_tsc = now;
        return;
    }
    if now.wrapping_sub(last) < period || d.pending_virq.is_some() {
        return;
    }
    // Keep the phase, but drop ticks the guest was too slow to take.
    d.pit.ch0_last_tsc = if now - last > 4 * period {
        now
    } else {
        last + period
    };
    if d.nr_vcpus > 1 {
        let _g = crate::domain::lock_dom(d.id);
        if d.ioapic.route_gsi(2).is_some() {
            d.raise_gsi(hhdm, 2);
        } else if d.pic.master_imr() & 1 == 0 {
            d.pending_virq = Some(d.pic.master_vector_base());
        }
    } else if let Some(vec) = d.ioapic.route_gsi(2) {
        d.pending_virq = Some(vec);
    } else if d.pic.master_imr() & 1 == 0 {
        d.pending_virq = Some(d.pic.master_vector_base());
    }
}

/// Legacy vector used for COM1 RX (IRQ 4) while IOAPIC GSI 4 is masked.
const COM1_LEGACY_VECTOR: u8 = 0x24;
/// COM1 is wired to GSI 4.
const COM1_GSI: u8 = 4;

/// Deliver `d.pending_virq` before `VMRUN`: inject through EVENT_INJ when the guest can take
/// an interrupt now, otherwise arm `V_IRQ` + the VINTR intercept so it exits at `sti`.
pub(crate) fn prepare_virq(hhdm: u64, d: &mut Domain) {
    use svm_defs::*;
    if d.pending_virq.is_none() && !d.virq_backlog.is_empty() {
        d.pending_virq = Some(d.virq_backlog.remove(0));
    }
    if d.pending_virq.is_none() {
        let _g = d.dom_guard();
        if let Some(vec) = d.vlapic.pop_irr() {
            d.pending_virq = Some(vec);
        }
    }
    if d.pending_virq.is_none() {
        let _g = d.dom_guard();
        if d.uart.irq_pending() {
            if d.nr_vcpus <= 1 {
                d.pending_virq = Some(d.ioapic.route_gsi(COM1_GSI).unwrap_or(COM1_LEGACY_VECTOR));
            } else if d.ioapic.route_gsi(COM1_GSI).is_some() {
                d.raise_gsi(hhdm, COM1_GSI);
                if let Some(vec) = d.vlapic.pop_irr() {
                    d.pending_virq = Some(vec);
                }
            } else {
                d.pending_virq = Some(COM1_LEGACY_VECTOR);
            }
        }
    }
    let Some(mut vec) = d.pending_virq else {
        return;
    };
    // 0x24 is also a vector the guest may program for another device (Linux handed it to
    // virtio-blk once virtio-input shifted the allocation); it only means "COM1" when no IOAPIC
    // pin routes to it.
    let com1_sentinel = vec == COM1_LEGACY_VECTOR
        && !(0..24u8).any(|gsi| d.ioapic.route_gsi(gsi) == Some(COM1_LEGACY_VECTOR));
    // COM1 IRQ 4 is level-like: once the guest clears IER (ttyS0 shutdown) or drains RX,
    // deassert the stale vector instead of injecting it into a guest with no handler.
    // Card 45.1: Linux's x86 vector-sharing assigns the *same* vector number to different IRQs
    // on different CPUs (e.g. GSI 4 `ttyS0` on CPU1 and GSI 12 `virtio-snd` on CPU0 both at
    // 0x23 when a 2-vCPU guest allocates vectors). Only treat `vec` as COM1 when no other GSI
    // routes to it; otherwise the focused/other device's interrupt would be silently dropped.
    let other_gsi_on_vec =
        (0..24u8).any(|gsi| gsi != COM1_GSI && d.ioapic.route_gsi(gsi) == Some(vec));
    let com1_routed = d.ioapic.route_gsi(COM1_GSI) == Some(vec) && !other_gsi_on_vec;
    if (com1_sentinel || com1_routed) && !d.uart.irq_pending() {
        d.pending_virq = None;
        disarm_vintr(d);
        return;
    }
    // COM1 RX is raised as legacy vector 0x24 (GSI 4); honour an unmasked IOAPIC route.
    if com1_sentinel {
        if let Some(routed) = d.ioapic.route_gsi(COM1_GSI) {
            vec = routed;
            d.pending_virq = Some(vec);
        }
    }
    let mut v = d.vcpu.view();
    if v.u32_at(OFF_EVENT_INJ) & EVENT_INJ_VALID != 0 {
        return; // an event is already queued; retry on the next entry
    }
    let w3 = v.u32_at(OFF_INTERCEPT_W3);
    let ic = v.u32_at(OFF_INT_CTL);
    let can_take =
        v.u64_at(OFF_RFLAGS) & RFLAGS_IF != 0 && v.u32_at(OFF_INT_STATE) & INT_STATE_SHADOW == 0;
    if can_take {
        v.set_u32(OFF_INTERCEPT_W3, w3 & !W3_VINTR);
        v.set_u32(
            OFF_INT_CTL,
            ic & !(INT_CTL_V_IRQ | (0xF << INT_CTL_V_INTR_PRIO_SHIFT)),
        );
        v.set_u64(OFF_EVENT_INJ, event_inj(vec, EVT_EXT_INTR, None));
        d.pending_virq = None;
        d.halted = false;
    } else {
        v.set_u32(OFF_INTERCEPT_W3, w3 | W3_VINTR);
        v.set_u32(
            OFF_INT_CTL,
            ic | INT_CTL_V_IRQ | (0xF << INT_CTL_V_INTR_PRIO_SHIFT),
        );
        v.set_u32(OFF_INT_VECTOR, vec as u32);
    }
}

/// Clear `V_IRQ` and the VINTR intercept (the next `prepare_virq` injects via EVENT_INJ).
fn disarm_vintr(d: &mut Domain) {
    use svm_defs::*;
    let mut v = d.vcpu.view();
    let w3 = v.u32_at(OFF_INTERCEPT_W3);
    let ic = v.u32_at(OFF_INT_CTL);
    v.set_u32(OFF_INTERCEPT_W3, w3 & !W3_VINTR);
    v.set_u32(
        OFF_INT_CTL,
        ic & !(INT_CTL_V_IRQ | (0xF << INT_CTL_V_INTR_PRIO_SHIFT)),
    );
}

/// Run one domain until it yields, halts or dies.
fn run_until_switch(hhdm: u64, d: &mut Domain) -> Outcome {
    // Extended FPU state is per domain: restore on slice entry, save on every exit path.
    d.fpu_load();
    let o = run_slice_inner(hhdm, d);
    d.fpu_save();
    o
}

/// VMEXIT_XSETBV (APM vol.2 appendix C).
const EXIT_XSETBV: u64 = 0x8D;

/// Emulate a guest XSETBV: only XCR0 with a legal value from CPL 0 is accepted; anything else
/// gets #GP(0) (and #UD when the guest never enabled CR4.OSXSAVE).
fn handle_xsetbv(d: &mut Domain) -> Outcome {
    let host = crate::cpuid::host_xcr0();
    let index = d.vcpu.regs.rcx as u32;
    let val = (d.vcpu.rax() & 0xFFFF_FFFF) | (d.vcpu.regs.rdx << 32);
    let mut v = d.vcpu.view();
    if host == 0 || v.u64_at(svm_defs::OFF_CR4) & crate::cpuid::CR4_OSXSAVE == 0 {
        v.set_u64(svm_defs::OFF_EVENT_INJ, svm_defs::event_inj(6, 3, None));
        return Outcome::Resume;
    }
    if (v.u32_at(svm_defs::OFF_CPL & !3) >> 24) != 0
        || index != 0
        || !crate::cpuid::xcr0_valid(val, host)
    {
        v.set_u64(svm_defs::OFF_EVENT_INJ, svm_defs::event_inj(13, 3, Some(0)));
        return Outcome::Resume;
    }
    d.xcr0 = val;
    // SAFETY: CR4.OSXSAVE is set on the host and `val` was validated against the host mask.
    unsafe { arch_x86_64::cpu::xsetbv(val) };
    // SAFETY: NPT guests use nRIP; advance_rip refuses the unsafe fallback then.
    if unsafe { d.vcpu.advance_rip() } {
        Outcome::Resume
    } else {
        Outcome::Fatal
    }
}

/// Wait host-side for the next vLAPIC timer expiry after an idle guest HLT. Returns true when a
/// virtual interrupt became pending (caller re-enters VMRUN), false when a host timer preempted
/// the wait (caller yields and the scheduler budget counts it) or no timer is armed.
fn hlt_wait_for_timer(d: &mut Domain) -> bool {
    if !d.vlapic.is_enabled()
        || d.vlapic.timer_ccr == 0
        || d.vlapic.lvt_timer & vlapic::LVT_MASK_BIT != 0
    {
        return false;
    }
    let shift = lapic_divide_shift(d.vlapic.timer_dcr);
    let tsc_khz = crate::cpuid::tsc_khz() as u128;
    let bus_khz = crate::cpuid::APIC_BUS_KHZ as u128;
    let bus_ticks = (d.vlapic.timer_ccr as u128) << shift;
    let cycles = ((bus_ticks * tsc_khz) / bus_khz).min(tsc_khz.saturating_mul(10)) as u64;
    let cycles = cycles.max(1);
    // SAFETY: RDTSC is unprivileged and side-effect free.
    let start = unsafe { core::arch::x86_64::_rdtsc() };
    let cpu = crate::smp::current_cpu();
    let mut last_tick = arch_x86_64::lapic::ticks();
    let mut spins = 0u32;
    loop {
        vlapic_sync(d);
        if halt_wake_pending(d) {
            return true;
        }
        // SAFETY: RDTSC is unprivileged and side-effect free.
        let now = unsafe { core::arch::x86_64::_rdtsc() };
        if now.wrapping_sub(start) >= cycles {
            break;
        }
        if spins & 0x3F == 0 {
            // SAFETY: the host IDT is loaded; a one-instruction interrupt window services a
            // pending host LAPIC timer (which only records EOI and bumps the tick counter).
            unsafe {
                core::arch::asm!("sti", "nop", "cli", options(nomem, nostack));
            }
            let t = arch_x86_64::lapic::ticks();
            if t != last_tick {
                last_tick = t;
                cpu.preempted
                    .store(true, core::sync::atomic::Ordering::Relaxed);
                return false;
            }
        }
        spins = spins.wrapping_add(1);
        core::hint::spin_loop();
    }
    vlapic_sync(d);
    halt_wake_pending(d)
}

/// True when the halted vCPU has any deliverable IRQ pending: a queued virtual vector
/// (`pending_virq`/`virq_backlog`), a latched vLAPIC IRR entry (IOAPIC/PIC/virtio-input
/// injection on multi-vCPU guests goes through the redirection table into IRR), or an armed
/// UART RX interrupt. `hlt_wait_for_timer` polls this so an input event wakes the guest
/// immediately instead of waiting for the next vLAPIC timer deadline.
fn halt_wake_pending(d: &Domain) -> bool {
    d.pending_virq.is_some() || !d.virq_backlog.is_empty() || d.uart.irq_pending() || {
        let irr = if d.nr_vcpus > 1 {
            let _g = crate::domain::lock_dom(d.id);
            d.vlapic.irr.iter().any(|&w| w != 0)
        } else {
            d.vlapic.irr.iter().any(|&w| w != 0)
        };
        irr
    }
}

fn run_slice_inner(hhdm: u64, d: &mut Domain) -> Outcome {
    loop {
        prepare_virq(hhdm, d);
        let (asid, tlb_ctl) = crate::smp::prepare_asid(d);
        {
            let mut v = d.vcpu.view();
            v.set_u32(svm_defs::OFF_ASID, asid);
            v.set_u32(svm_defs::OFF_TLB_CTL, tlb_ctl);
        }
        // SAFETY: SVM enabled, VMCB consistent, CPL 0. Host IF=1 is required for
        // V_INTR_MASKING to allow physical LAPIC timer preemption (VMEXIT_INTR).
        // Untrusted guest exits issue CPUID-gated IBPB before returning to host Rust code.
        let do_ibpb = !d.privileged && crate::sec::ibpb_enabled();
        unsafe {
            core::arch::asm!("sti", options(nomem, nostack));
            d.vcpu.run_with_ibpb(do_ibpb);
            core::arch::asm!("cli", options(nomem, nostack));
        }
        let (code, info1, info2) = d.vcpu.exit_info();
        // Record VMEXIT for flight recorder (card 36.0).
        crate::trace::record_vmexit(d.id as u16, d.active_vcpu as u8, code, info1, info2);
        match code {
            svm_defs::EXIT_VMMCALL => match hypercall::dispatch(hhdm, d) {
                Outcome::Resume => continue,
                o => return o,
            },
            svm_defs::EXIT_IOIO => {
                let io = svm_defs::IoioInfo::decode(info1, info2);
                let is_pci =
                    (crate::pci::PCI_PORT_FIRST..=crate::pci::PCI_PORT_LAST).contains(&io.port);
                let is_virtio = (crate::virtio::VIRTIO_PORT_FIRST
                    ..=crate::virtio::VIRTIO_PORT_LAST)
                    .contains(&io.port);
                if (crate::uart16550::UART_PORT_FIRST..=crate::uart16550::UART_PORT_LAST)
                    .contains(&io.port)
                    || matches!(io.port, 0x20..=0x21 | 0xA0..=0xA1 | 0x40..=0x43 | 0x61 | 0x70..=0x71 | 0x80)
                {
                    if io.string || io.rep || io.size == 0 {
                        arch_x86_64::serial_println!("[p3] unexpected exit {:#x}", code);
                        d.set_exit_reason(format_args!(
                            "io port={:#x} str={} rep={} sz={}",
                            io.port,
                            u8::from(io.string),
                            u8::from(io.rep),
                            io.size
                        ));
                        return Outcome::Fatal;
                    }
                    let _dom_guard = d.dom_guard();
                    let rax = d.vcpu.rax();
                    let mask: u64 = match io.size {
                        1 => 0xFF,
                        2 => 0xFFFF,
                        _ => 0xFFFF_FFFF,
                    };
                    let v = if (crate::uart16550::UART_PORT_FIRST
                        ..=crate::uart16550::UART_PORT_LAST)
                        .contains(&io.port)
                    {
                        let id = d.id;
                        d.uart
                            .handle_io(id, io.port, !io.is_in, (rax & mask) as u32)
                    } else if matches!(io.port, 0x20..=0x21 | 0xA0..=0xA1) {
                        d.pic.handle_io(io.port, !io.is_in, (rax & mask) as u32)
                    } else if d.id == 1 && matches!(io.port, 0x70..=0x71) && io.size == 1 {
                        // Allow dom0 to read the host CMOS RTC (0x70/0x71) for wall-clock epoch sync.
                        if io.is_in {
                            let b: u8;
                            // SAFETY: port 0x70/0x71 are standard CMOS RTC I/O ports, read on behalf of privileged dom0.
                            unsafe {
                                core::arch::asm!("in al, dx", out("al") b, in("dx") io.port, options(nomem, nostack, preserves_flags));
                            }
                            u32::from(b)
                        } else {
                            let b = (rax & 0xFF) as u8;
                            // SAFETY: port 0x70/0x71 are standard CMOS RTC I/O ports, written on behalf of privileged dom0.
                            unsafe {
                                core::arch::asm!("out dx, al", in("dx") io.port, in("al") b, options(nomem, nostack, preserves_flags));
                            }
                            0
                        }
                    } else {
                        // PIT Ch2 / port 0x61 are modelled; other legacy ports read 0.
                        d.pit.handle_io(io.port, !io.is_in, (rax & mask) as u32)
                    };
                    if io.is_in {
                        let new = if io.size == 4 {
                            v as u64
                        } else {
                            (rax & !mask) | (v as u64 & mask)
                        };
                        d.vcpu.set_rax(new);
                    }
                    d.vcpu.view().set_u64(svm_defs::OFF_RIP, io.next_rip);
                    continue;
                }
                if !(is_pci || is_virtio) && !io.string && !io.rep && io.size != 0 {
                    // Unclaimed port: like an empty ISA bus, reads float high and writes vanish.
                    if io.is_in {
                        let mask: u64 = match io.size {
                            1 => 0xFF,
                            2 => 0xFFFF,
                            _ => 0xFFFF_FFFF,
                        };
                        let rax = d.vcpu.rax();
                        let val = if io.port == linux_boot::acpi::PM_TMR_PORT as u16 {
                            pm_timer_read_port(io.port, mask)
                        } else {
                            mask
                        };
                        let new = if io.size == 4 {
                            val
                        } else {
                            (rax & !mask) | val
                        };
                        d.vcpu.set_rax(new);
                    }
                    d.vcpu.view().set_u64(svm_defs::OFF_RIP, io.next_rip);
                    continue;
                }
                if !(is_pci || is_virtio) || io.string || io.rep || io.size == 0 {
                    arch_x86_64::serial_println!(
                        "[p3] unexpected exit {:#x} port={:#x} in={} size={} str={} rep={}",
                        code,
                        io.port,
                        io.is_in,
                        io.size,
                        io.string,
                        io.rep
                    );
                    d.set_exit_reason(format_args!(
                        "io port={:#x} in={} sz={} rip={:#x}",
                        io.port,
                        u8::from(io.is_in),
                        io.size,
                        d.vcpu.view().u64_at(svm_defs::OFF_RIP)
                    ));
                    return Outcome::Fatal;
                }
                let rax = d.vcpu.rax();
                let mask: u64 = match io.size {
                    1 => 0xFF,
                    2 => 0xFFFF,
                    _ => 0xFFFF_FFFF,
                };
                let data = (rax & mask) as u32;
                let v = if is_virtio {
                    let (v, irq) = {
                        let _dev_g = d.dev_guard(crate::virtio::VirtioDevices::lock_class(io.port));
                        let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
                        d.virtio.handle_io(
                            d.id,
                            d.active_vcpu as u8,
                            io.port,
                            io.size,
                            io.is_in,
                            data,
                            &ram,
                        )
                    };
                    if let Some(raised) = irq {
                        // PCI INTx: blk on GSI 10, console on GSI 11, vsock on GSI 12. A masked pin is not
                        // delivered; the guest finds the work via ISR/used ring.
                        let gsi = if raised == crate::virtio::SND_IRQ {
                            crate::pci::SND_GSI
                        } else if raised == crate::virtio::BLK2_IRQ {
                            crate::pci::BLK2_GSI
                        } else if raised == crate::virtio::BLK3_IRQ {
                            crate::pci::COW_GSI
                        } else if raised == crate::virtio::BLK4_IRQ {
                            crate::pci::HOME_GSI
                        } else if raised == crate::virtio::VSOCK_IRQ {
                            crate::pci::VSOCK_GSI
                        } else if raised == crate::virtio::BLK_IRQ {
                            crate::pci::BLK_GSI
                        } else {
                            crate::pci::CONSOLE_GSI
                        };
                        let _dom_g = d.dom_guard();
                        d.raise_gsi(hhdm, gsi);
                    }
                    v
                } else {
                    let _dom_g = d.dom_guard();
                    d.pci.handle_io(io.port, io.size, io.is_in, data)
                };
                if io.is_in {
                    // 8/16-bit keep the upper RAX bits; 32-bit zero-extends.
                    let new = if io.size == 4 {
                        v as u64
                    } else {
                        (rax & !mask) | v as u64
                    };
                    d.vcpu.set_rax(new);
                }
                d.vcpu.view().set_u64(svm_defs::OFF_RIP, io.next_rip);
                continue;
            }
            svm_defs::EXIT_INTR => {
                // A physical interrupt (LAPIC timer) is pending. GIF is set again
                // after VMRUN but host IF is 0: open a one-instruction window so
                // the IDT handler runs and sends EOI, then preempt the guest.
                // SAFETY: the IDT is loaded; the handler for vector 0x20 only
                // touches atomics and the LAPIC EOI register. IF is cleared again.
                unsafe { core::arch::asm!("sti", "nop", "cli") };
                crate::smp::current_cpu()
                    .preempted
                    .store(true, core::sync::atomic::Ordering::Relaxed);
                vlapic_sync(d);
                pit0_tick(hhdm, d);
                snd_tick(hhdm, d);
                return Outcome::Yield;
            }
            svm_defs::EXIT_CPUID => match crate::cpuid::handle_cpuid(d) {
                Outcome::Resume => continue,
                o => return o,
            },
            svm_defs::EXIT_MSR => match crate::msr::handle_msr(d, info1) {
                Outcome::Resume => continue,
                o => return o,
            },
            EXIT_XSETBV => match handle_xsetbv(d) {
                Outcome::Resume => continue,
                o => return o,
            },
            svm_defs::EXIT_VINTR => {
                disarm_vintr(d);
                continue;
            }
            svm_defs::EXIT_HLT => {
                // With IF=0 nothing can ever wake the guest: keep the legacy "hlt = finished".
                if d.vcpu.view().u64_at(svm_defs::OFF_RFLAGS) & svm_defs::RFLAGS_IF == 0 {
                    let id = d.id;
                    d.uart.flush(id);
                    d.set_exit_reason(format_args!("clean-halt"));
                    return Outcome::Halt;
                }
                // SAFETY: NPT guests need nRIP; advance_rip refuses the unsafe fallback then.
                if !unsafe { d.vcpu.advance_rip() } {
                    d.set_exit_reason(format_args!(
                        "hlt-no-nrip rip={:#x}",
                        d.vcpu.view().u64_at(svm_defs::OFF_RIP)
                    ));
                    return Outcome::Fatal;
                }
                vlapic_sync(d);
                pit0_tick(hhdm, d);
                snd_tick(hhdm, d);
                let has_irr = d.nr_vcpus > 1 && {
                    let _g = crate::domain::lock_dom(d.id);
                    d.vlapic.irr.iter().any(|&w| w != 0)
                };
                if d.pending_virq.is_some() || has_irr {
                    continue; // prepare_virq injects on the next iteration
                }
                // Card 43.0: a guest waiting in HLT must not spin VMRUN/VMEXIT(HLT) until
                // its timer fires. Wait host-side for the next vLAPIC timer deadline while
                // servicing the host preemption timer (which bounds the slice quantum); a
                // host tick returns Yield with `preempted` set so the scheduler budget counts.
                if hlt_wait_for_timer(d) {
                    continue;
                }
                d.halted = true;
                return Outcome::Yield;
            }
            svm_defs::EXIT_SHUTDOWN => {
                let rip = d.vcpu.view().u64_at(svm_defs::OFF_RIP);
                arch_x86_64::serial_println!(
                    "[sched] d{} died: guest shutdown (triple fault)",
                    d.id
                );
                d.set_exit_reason(format_args!("triple-fault rip={:#x}", rip));
                return Outcome::Fatal;
            }
            svm_defs::EXIT_NPF => {
                let n = svm_defs::NpfInfo::decode(info1, info2);
                // Dirty-page tracking (card 38.2): a write fault on an NPT page whose RW bit was
                // cleared by `SnapDirtyArm` marks the page dirty and restores write access, then
                // re-executes the store.
                if n.write && crate::snapshot::on_write(hhdm, &*d, n.gpa) {
                    continue;
                }
                if (vlapic::VLAPIC_BASE_GPA..vlapic::VLAPIC_BASE_GPA + vlapic::VLAPIC_PAGE_SIZE)
                    .contains(&n.gpa)
                    && handle_vlapic_mmio(hhdm, d, n.gpa)
                {
                    continue;
                }
                if let Some(off) = d.pci.gpu_bar4_offset(n.gpa)
                    && handle_modern_mmio(hhdm, d, ModernDev::Gpu, off)
                {
                    continue;
                }
                if let Some(off) = d.pci.input_bar4_offset(n.gpa)
                    && handle_modern_mmio(hhdm, d, ModernDev::Input, off)
                {
                    continue;
                }
                if let Some(off) = d.pci.input_ptr_bar4_offset(n.gpa)
                    && handle_modern_mmio(hhdm, d, ModernDev::InputPtr, off)
                {
                    continue;
                }
                if let Some(off) = d.pci.net_bar4_offset(n.gpa)
                    && handle_modern_mmio(hhdm, d, ModernDev::Net, off)
                {
                    continue;
                }
                if let Some(off) = d.pci.snd_bar4_offset(n.gpa)
                    && handle_modern_mmio(hhdm, d, ModernDev::Snd, off)
                {
                    continue;
                }
                if (ioapic::IOAPIC_BASE_GPA..ioapic::IOAPIC_BASE_GPA + ioapic::IOAPIC_PAGE_SIZE)
                    .contains(&n.gpa)
                    && {
                        let _g = d.dom_guard();
                        handle_ioapic_mmio(hhdm, d, n.gpa)
                    }
                {
                    continue;
                }
                // Record unhandled/fatal page fault for flight recorder (card 36.0).
                let rip = d.vcpu.view().u64_at(svm_defs::OFF_RIP);
                crate::trace::record_fault(
                    d.id as u16,
                    d.active_vcpu as u8,
                    0x0E, // #PF vector
                    info1,
                    rip,
                );
                arch_x86_64::serial_println!(
                    "[npf] gpa={:#x} present={} write={} fetch={}",
                    n.gpa,
                    n.present,
                    n.write,
                    n.fetch
                );
                d.set_exit_reason(format_args!(
                    "npf gpa={:#x} w={} f={} rip={:#x}",
                    n.gpa,
                    u8::from(n.write),
                    u8::from(n.fetch),
                    rip
                ));
                return Outcome::Fatal;
            }
            _ => {
                let rip = d.vcpu.view().u64_at(svm_defs::OFF_RIP);
                let rsp = d.vcpu.view().u64_at(svm_defs::OFF_RSP);
                let bytes = fetch_insn(hhdm, d, rip).unwrap_or([0u8; 15]);
                let ret_addr = fetch_insn(hhdm, d, rsp)
                    .map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
                    .unwrap_or(0);
                arch_x86_64::serial_println!(
                    "[p3] unexpected exit {:#x} d{} rip={:#x} rsp={:#x} [rsp]={:#x} insn={:02x?}",
                    code,
                    d.id,
                    rip,
                    rsp,
                    ret_addr,
                    &bytes[..8]
                );
                d.set_exit_reason(format_args!(
                    "vmexit={:#x} rip={:#x} insn={:02x}{:02x}{:02x}{:02x}",
                    code, rip, bytes[0], bytes[1], bytes[2], bytes[3]
                ));
                return Outcome::Fatal;
            }
        }
    }
}

/// A decoded `mov` touching a single 32-bit memory operand.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum MovOp {
    /// `mov r32, [mem]`
    Load { reg: u8 },
    /// `mov [mem], r32`
    Store { reg: u8 },
    /// `mov dword ptr [mem], imm32`
    StoreImm { imm: u32 },
}

/// Decode `mov r32,[m]` (8B), `mov [m],r32` (89) and `mov dword [m],imm32` (C7 /0), with an
/// optional REX prefix, ModRM, SIB and displacement. Returns the op and instruction length.
pub(crate) fn decode_mov(b: &[u8]) -> Option<(MovOp, u64)> {
    let mut i = 0;
    let mut rex = 0u8;
    if (0x40..=0x4F).contains(b.first()?) {
        rex = b[0];
        i = 1;
    }
    let opc = *b.get(i)?;
    let modrm = *b.get(i + 1)?;
    i += 2;
    let md = modrm >> 6;
    let reg = ((modrm >> 3) & 7) | ((rex & 4) << 1);
    let rm = modrm & 7;
    if md == 3 {
        return None; // register operand: not a memory access
    }
    let mut disp = match md {
        1 => 1,
        2 => 4,
        _ => 0,
    };
    if rm == 4 {
        let sib = *b.get(i)?;
        i += 1;
        if md == 0 && sib & 7 == 5 {
            disp = 4;
        }
    } else if md == 0 && rm == 5 {
        disp = 4; // RIP-relative disp32
    }
    i += disp;
    let op = match opc {
        0x8B => MovOp::Load { reg },
        0x89 => MovOp::Store { reg },
        0xC7 if modrm & 0x38 == 0 => {
            let imm = u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?);
            i += 4;
            MovOp::StoreImm { imm }
        }
        _ => return None,
    };
    if i > b.len() {
        return None;
    }
    Some((op, i as u64))
}

fn gpr_get(d: &Domain, n: u8) -> u64 {
    let r = &d.vcpu.regs;
    match n {
        0 => d.vcpu.rax(),
        1 => r.rcx,
        2 => r.rdx,
        3 => r.rbx,
        4 => d.vcpu.view().u64_at(svm_defs::OFF_RSP),
        5 => r.rbp,
        6 => r.rsi,
        7 => r.rdi,
        8 => r.r8,
        9 => r.r9,
        10 => r.r10,
        11 => r.r11,
        12 => r.r12,
        13 => r.r13,
        14 => r.r14,
        _ => r.r15,
    }
}

fn gpr_set(d: &mut Domain, n: u8, val: u64) {
    match n {
        0 => d.vcpu.set_rax(val),
        4 => d.vcpu.view().set_u64(svm_defs::OFF_RSP, val),
        _ => {
            let r = &mut d.vcpu.regs;
            let slot = match n {
                1 => &mut r.rcx,
                2 => &mut r.rdx,
                3 => &mut r.rbx,
                5 => &mut r.rbp,
                6 => &mut r.rsi,
                7 => &mut r.rdi,
                8 => &mut r.r8,
                9 => &mut r.r9,
                10 => &mut r.r10,
                11 => &mut r.r11,
                12 => &mut r.r12,
                13 => &mut r.r13,
                14 => &mut r.r14,
                _ => &mut r.r15,
            };
            *slot = val;
        }
    }
}

/// Emulate the guest instruction at RIP (virtual when CR0.PG is set) that faulted on the vLAPIC page.
/// Returns false when the instruction cannot be decoded (caller treats the NPF as fatal).
/// Translate a guest-virtual address through the guest's own 4-level page tables (CR3).
/// Returns `None` for unmapped addresses or tables outside the domain's RAM.
fn guest_va_to_gpa(hhdm: u64, d: &Domain, va: u64) -> Option<u64> {
    let mut table = d.vcpu.view().u64_at(svm_defs::OFF_CR3) & 0x000F_FFFF_FFFF_F000;
    for level in (1..=4u32).rev() {
        let idx = (va >> (12 + 9 * (level - 1))) & 0x1FF;
        let hpa = d.extents.translate(table + idx * 8, 8)?;
        // SAFETY: `translate` verified the 8 bytes lie inside the domain's RAM extent, which is
        // mapped in the HHDM; the guest is stopped (single CPU).
        let e = unsafe { core::ptr::read_unaligned((hhdm + hpa) as *const u64) };
        if e & 1 == 0 {
            return None;
        }
        if level == 1 || (level <= 3 && e & (1 << 7) != 0) {
            let shift = 12 + 9 * (level - 1);
            let mask = (1u64 << shift) - 1;
            return Some((e & 0x000F_FFFF_FFFF_F000 & !mask) | (va & mask));
        }
        table = e & 0x000F_FFFF_FFFF_F000;
    }
    None
}

/// Fetch up to 15 instruction bytes at guest RIP, following the guest page tables when
/// paging is on (CR0.PG). Bytes beyond an unmapped page stay zero.
fn fetch_insn(hhdm: u64, d: &Domain, rip: u64) -> Option<[u8; 15]> {
    let paging = d.vcpu.view().u64_at(svm_defs::OFF_CR0) & (1 << 31) != 0;
    let cs_base = if paging {
        0
    } else {
        d.vcpu.view().seg(svm_defs::OFF_CS).3
    };
    let mut buf = [0u8; 15];
    let mut done = 0usize;
    while done < buf.len() {
        let va = rip + done as u64;
        let gpa = if paging {
            guest_va_to_gpa(hhdm, d, va)
        } else {
            Some(cs_base.wrapping_add(va))
        };
        let Some(gpa) = gpa else {
            break;
        };
        let n = (4096 - (gpa & 4095) as usize).min(buf.len() - done);
        let Some(hpa) = d.extents.translate(gpa, n as u64) else {
            break;
        };
        // SAFETY: `translate` verified `n` bytes at `gpa` lie inside this domain's RAM extent,
        // which is mapped in the HHDM; the guest is stopped (single CPU).
        unsafe {
            core::ptr::copy_nonoverlapping((hhdm + hpa) as *const u8, buf[done..].as_mut_ptr(), n);
        }
        done += n;
    }
    if done == 0 { None } else { Some(buf) }
}

/// ACPI PM timer frequency in Hz.
const PM_TMR_HZ: u128 = 3_579_545;

/// Free-running 24-bit ACPI PM timer derived directly from the host TSC at the calibrated
/// frequency, so it tracks the guest's RDTSC exactly with zero cumulative drift.
fn pm_timer_read() -> u64 {
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    let tsc = unsafe { core::arch::x86_64::_rdtsc() } as u128;
    ((tsc * PM_TMR_HZ / (crate::cpuid::tsc_khz() as u128 * 1000)) & 0xFF_FFFF) as u64
}

/// Read the ACPI PM timer byte lane `port` (`0x608..=0x60B`) masked to `mask`.
fn pm_timer_read_port(port: u16, mask: u64) -> u64 {
    let first = linux_boot::acpi::PM_TMR_PORT as u16;
    let shift = port.saturating_sub(first).min(3) * 8;
    (pm_timer_read() >> shift) & mask
}

/// xAPIC timer divide configuration -> log2(divisor) shift count.
fn lapic_divide_shift(dcr: u32) -> u32 {
    match ((dcr >> 1) & 4) | (dcr & 3) {
        7 => 0,
        n => n + 1,
    }
}

/// Convert a host TSC delta into virtual LAPIC timer counts (APIC bus is `APIC_BUS_KHZ`).
fn tsc_to_apic_delta(tsc_delta: u64) -> u64 {
    let khz = crate::cpuid::tsc_khz() as u128;
    if khz == 0 {
        return tsc_delta;
    }
    ((tsc_delta as u128 * crate::cpuid::APIC_BUS_KHZ as u128) / khz) as u64
}

/// Advance the vLAPIC timer by the TSC time elapsed since the last sync (scaled by the
/// divide configuration) and queue its interrupt when it expires.
pub(crate) fn vlapic_sync(d: &mut Domain) {
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    let now = unsafe { core::arch::x86_64::_rdtsc() };
    let last = core::mem::replace(&mut d.vlapic_tsc, now);
    if last == 0 {
        return;
    }
    let dcr = d.vlapic.timer_dcr;
    let shift = lapic_divide_shift(dcr);
    let delta = (tsc_to_apic_delta(now.wrapping_sub(last)) >> shift).min(u32::MAX as u64) as u32;
    if let Some(vec) = d.vlapic.tick(delta) {
        d.raise_virq(vec);
    }
}

/// Cumulative fast-path xAPIC EOI/TPR MMIO VMEXITs handled without `DOM_DEV_LOCKS` (card 34.1).
pub static FAST_APIC_EXITS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Fast-path handler for xAPIC `EOI` (`0xFEE0_00B0`) and `TPR` (`0xFEE0_0080`) MMIO writes
/// (card 34.1): skips `vlapic_sync` and never acquires `DOM_DEV_LOCKS`.
#[inline]
fn handle_vlapic_fast_eoi_tpr(hhdm: u64, d: &mut Domain, gpa: u64) -> bool {
    let off = (gpa - vlapic::VLAPIC_BASE_GPA) as u32;
    if off != vlapic::REG_EOI && off != vlapic::REG_TPR {
        return false;
    }
    let rip = d.vcpu.view().u64_at(svm_defs::OFF_RIP);
    let Some(buf) = fetch_insn(hhdm, d, rip) else {
        return false;
    };
    let Some((op, len)) = decode_mov(&buf) else {
        return false;
    };
    match op {
        MovOp::Store { reg } => {
            let v = gpr_get(d, reg) as u32;
            if off == vlapic::REG_EOI {
                d.vlapic.ack_eoi();
            } else {
                d.vlapic.tpr = v & 0xFF;
            }
        }
        MovOp::StoreImm { imm } => {
            if off == vlapic::REG_EOI {
                d.vlapic.ack_eoi();
            } else {
                d.vlapic.tpr = imm & 0xFF;
            }
        }
        MovOp::Load { reg } => {
            let v = if off == vlapic::REG_TPR {
                d.vlapic.tpr
            } else {
                0
            };
            gpr_set(d, reg, v as u64);
        }
    }
    d.vcpu.view().set_u64(svm_defs::OFF_RIP, rip + len);
    FAST_APIC_EXITS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    true
}

fn handle_vlapic_mmio(hhdm: u64, d: &mut Domain, gpa: u64) -> bool {
    if handle_vlapic_fast_eoi_tpr(hhdm, d, gpa) {
        return true;
    }
    vlapic_sync(d);
    let rip = d.vcpu.view().u64_at(svm_defs::OFF_RIP);
    let Some(buf) = fetch_insn(hhdm, d, rip) else {
        return false;
    };
    let Some((op, len)) = decode_mov(&buf) else {
        return false;
    };
    let off = (gpa - vlapic::VLAPIC_BASE_GPA) as u32;
    let mut ipi = None;
    match op {
        MovOp::Load { reg } => {
            let v = d.vlapic.mmio_read(off);
            gpr_set(d, reg, v as u64);
        }
        MovOp::Store { reg } => {
            let v = gpr_get(d, reg) as u32;
            ipi = d.vlapic.mmio_write_icr(off, v);
        }
        MovOp::StoreImm { imm } => {
            ipi = d.vlapic.mmio_write_icr(off, imm);
        }
    }
    d.vcpu.view().set_u64(svm_defs::OFF_RIP, rip + len);
    if let Some(req) = ipi {
        let _g = d.dom_guard();
        d.deliver_ipi(req);
        if req.delivery_mode == vlapic::DELIVERY_FIXED {
            for ap in &d.ap_vcpus {
                let host_apic = ap.host_apic_id.load(core::sync::atomic::Ordering::Acquire);
                if host_apic != u32::MAX {
                    crate::smp::kick_host_apic(hhdm, host_apic);
                }
            }
        }
    }
    true
}

/// Modern virtio-pci devices that live behind a BAR4 MMIO window.
#[derive(Clone, Copy)]
enum ModernDev {
    Gpu,
    Input,
    InputPtr,
    Net,
    Snd,
}

impl ModernDev {
    const fn lock_class(self) -> crate::domain::DevLock {
        use crate::domain::DevLock;
        match self {
            Self::Gpu => DevLock::Gpu,
            Self::Input | Self::InputPtr => DevLock::Input,
            Self::Net => DevLock::Net,
            Self::Snd => DevLock::Snd,
        }
    }
}

/// Emulate the guest instruction at RIP that faulted on a modern virtio device's BAR4 window
/// (virtio-gpu, virtio-input or virtio-net registers). Handles 8/16/32-bit loads and stores; returns false when the
/// instruction cannot be decoded (caller treats the NPF as fatal).
fn handle_modern_mmio(hhdm: u64, d: &mut Domain, dev: ModernDev, off: u32) -> bool {
    let rip = d.vcpu.view().u64_at(svm_defs::OFF_RIP);
    let Some(buf) = fetch_insn(hhdm, d, rip) else {
        return false;
    };
    let Some(insn) = virtio_modern::mmio::decode(&buf) else {
        return false;
    };
    match insn.access {
        virtio_modern::mmio::Access::Load { reg, .. } => {
            let v = {
                let _dev_g = d.dev_guard(dev.lock_class());
                match dev {
                    ModernDev::Gpu => d.virtio.gpu.mmio_read(off, insn.size),
                    ModernDev::Input => d.virtio.input.mmio_read(off, insn.size),
                    ModernDev::InputPtr => d.virtio.input_ptr.mmio_read(off, insn.size),
                    ModernDev::Net => d.virtio.net.mmio_read(off, insn.size),
                    ModernDev::Snd => d.virtio.snd.mmio_read(off, insn.size),
                }
            };
            let new = insn.apply_load(gpr_get(d, reg), v);
            gpr_set(d, reg, new);
        }
        access => {
            let regval = match access {
                virtio_modern::mmio::Access::Store { reg, .. } => gpr_get(d, reg),
                _ => 0,
            };
            let val = insn.store_value(regval);
            let (raised, gsi) = {
                let _dev_g = d.dev_guard(dev.lock_class());
                let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
                match dev {
                    ModernDev::Gpu => (
                        d.virtio.gpu.mmio_write(off, insn.size, val, &ram),
                        crate::pci::GPU_GSI,
                    ),
                    ModernDev::Input => (
                        {
                            d.virtio.input.allowed = crate::virtio::input_allowed(d.id);
                            d.virtio.input.mmio_write(off, insn.size, val, &ram)
                        },
                        crate::pci::INPUT_GSI,
                    ),
                    ModernDev::InputPtr => (
                        {
                            d.virtio.input_ptr.allowed = crate::virtio::input_allowed(d.id);
                            d.virtio.input_ptr.mmio_write(off, insn.size, val, &ram)
                        },
                        crate::pci::INPUT_GSI,
                    ),
                    ModernDev::Net => (
                        d.virtio.net.mmio_write(off, insn.size, val, &ram),
                        crate::pci::NET_GSI,
                    ),
                    ModernDev::Snd => (
                        d.virtio.snd.mmio_write(
                            off,
                            insn.size,
                            val,
                            &ram,
                            d.id as u16,
                            d.active_vcpu as u8,
                        ),
                        crate::pci::SND_GSI,
                    ),
                }
            };
            if raised.is_some() {
                // PCI INTx on GSI 13/14/15; a masked pin is not delivered (the guest sees ISR/used ring).
                let _dom_g = d.dom_guard();
                d.raise_gsi(hhdm, gsi);
            }
        }
    }
    d.vcpu
        .view()
        .set_u64(svm_defs::OFF_RIP, rip + insn.len as u64);
    true
}

fn snd_tick(hhdm: u64, d: &mut Domain) {
    if !d.virtio.snd.is_running() {
        return;
    }
    let raised = {
        let _dev_g = d.dev_guard(crate::domain::DevLock::Snd);
        let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
        d.virtio.snd.tick(&ram, d.id as u16, d.active_vcpu as u8)
    };
    if raised {
        let _dom_g = d.dom_guard();
        d.raise_gsi(hhdm, crate::pci::SND_GSI);
    }
}

fn reassert_level_irqs(hhdm: u64, d: &mut Domain, off: u32, val: u32) {
    // When Linux unmasks a level-triggered IOAPIC pin (IOWIN write with mask bit 16 clear),
    // re-assert any virtio-blk/snd device whose legacy INTx line is still high (`isr_status != 0`).
    // Caller holds the domain lock; acquire each device lock briefly (`domain -> device`,
    // never two device locks simultaneously — card 47.1).
    if off == 0x10 && (val & (1 << 16)) == 0 {
        let (blk1, blk2, blk3, blk4) = {
            let _g = d.dev_guard(crate::domain::DevLock::Blk);
            (
                d.virtio.blk.isr_pending(),
                d.virtio.blk2.isr_pending(),
                d.virtio.blk3.isr_pending(),
                d.virtio.blk4.isr_pending(),
            )
        };
        if blk1 {
            d.raise_gsi(hhdm, crate::pci::BLK_GSI);
        }
        if blk2 {
            d.raise_gsi(hhdm, crate::pci::BLK2_GSI);
        }
        if blk3 {
            d.raise_gsi(hhdm, crate::pci::COW_GSI);
        }
        if blk4 {
            d.raise_gsi(hhdm, crate::pci::HOME_GSI);
        }
        let snd = {
            let _g = d.dev_guard(crate::domain::DevLock::Snd);
            d.virtio.snd.isr_pending()
        };
        if snd {
            d.raise_gsi(hhdm, crate::pci::SND_GSI);
        }
        let net = {
            let _g = d.dev_guard(crate::domain::DevLock::Net);
            d.virtio.net.isr_pending()
        };
        if net {
            d.raise_gsi(hhdm, crate::pci::NET_GSI);
        }
    }
}

fn handle_ioapic_mmio(hhdm: u64, d: &mut Domain, gpa: u64) -> bool {
    let rip = d.vcpu.view().u64_at(svm_defs::OFF_RIP);
    let Some(buf) = fetch_insn(hhdm, d, rip) else {
        return false;
    };
    let Some((op, len)) = decode_mov(&buf) else {
        return false;
    };
    let off = (gpa - ioapic::IOAPIC_BASE_GPA) as u32;
    match op {
        MovOp::Load { reg } => {
            let v = d.ioapic.mmio_read(off);
            gpr_set(d, reg, v as u64);
        }
        MovOp::Store { reg } => {
            let v = gpr_get(d, reg) as u32;
            d.ioapic.mmio_write(off, v);
            reassert_level_irqs(hhdm, d, off, v);
        }
        MovOp::StoreImm { imm } => {
            d.ioapic.mmio_write(off, imm);
            reassert_level_irqs(hhdm, d, off, imm);
        }
    }
    d.vcpu.view().set_u64(svm_defs::OFF_RIP, rip + len);
    true
}

// ---------------------------------------------------------------------------
// Parallel AP vCPU execution on physical host APs (card 31.2)
// ---------------------------------------------------------------------------

fn ap_gpr_get(vcpu: &arch_x86_64::svm::vmcb::SvmVcpu, n: u8) -> u64 {
    match n {
        0 => vcpu.rax(),
        1 => vcpu.regs.rcx,
        2 => vcpu.regs.rdx,
        3 => vcpu.regs.rbx,
        4 => vcpu.view().u64_at(svm_defs::OFF_RSP),
        5 => vcpu.regs.rbp,
        6 => vcpu.regs.rsi,
        7 => vcpu.regs.rdi,
        8 => vcpu.regs.r8,
        9 => vcpu.regs.r9,
        10 => vcpu.regs.r10,
        11 => vcpu.regs.r11,
        12 => vcpu.regs.r12,
        13 => vcpu.regs.r13,
        14 => vcpu.regs.r14,
        15 => vcpu.regs.r15,
        _ => 0,
    }
}

fn ap_gpr_set(vcpu: &mut arch_x86_64::svm::vmcb::SvmVcpu, n: u8, val: u64) {
    match n {
        0 => vcpu.set_rax(val),
        1 => vcpu.regs.rcx = val,
        2 => vcpu.regs.rdx = val,
        3 => vcpu.regs.rbx = val,
        4 => vcpu.view().set_u64(svm_defs::OFF_RSP, val),
        5 => vcpu.regs.rbp = val,
        6 => vcpu.regs.rsi = val,
        7 => vcpu.regs.rdi = val,
        8 => vcpu.regs.r8 = val,
        9 => vcpu.regs.r9 = val,
        10 => vcpu.regs.r10 = val,
        11 => vcpu.regs.r11 = val,
        12 => vcpu.regs.r12 = val,
        13 => vcpu.regs.r13 = val,
        14 => vcpu.regs.r14 = val,
        15 => vcpu.regs.r15 = val,
        _ => {}
    }
}

fn ap_va_to_gpa(
    hhdm: u64,
    extents: &gmem::Extents,
    vcpu: &arch_x86_64::svm::vmcb::SvmVcpu,
    va: u64,
) -> Option<u64> {
    let mut table = vcpu.view().u64_at(svm_defs::OFF_CR3) & 0x000F_FFFF_FFFF_F000;
    for level in (1..=4u32).rev() {
        let idx = (va >> (12 + 9 * (level - 1))) & 0x1FF;
        let hpa = extents.translate(table + idx * 8, 8)?;
        // SAFETY: `translate` verified the 8 bytes lie inside guest RAM mapped in HHDM.
        let e = unsafe { core::ptr::read_unaligned((hhdm + hpa) as *const u64) };
        if e & 1 == 0 {
            return None;
        }
        if level == 1 || (level <= 3 && e & (1 << 7) != 0) {
            let shift = 12 + 9 * (level - 1);
            let mask = (1u64 << shift) - 1;
            return Some((e & 0x000F_FFFF_FFFF_F000 & !mask) | (va & mask));
        }
        table = e & 0x000F_FFFF_FFFF_F000;
    }
    None
}

fn ap_fetch_insn(
    hhdm: u64,
    extents: &gmem::Extents,
    vcpu: &arch_x86_64::svm::vmcb::SvmVcpu,
    rip: u64,
) -> Option<[u8; 15]> {
    let paging = vcpu.view().u64_at(svm_defs::OFF_CR0) & (1 << 31) != 0;
    let cs_base = if paging {
        0
    } else {
        vcpu.view().seg(svm_defs::OFF_CS).3
    };
    let mut buf = [0u8; 15];
    let mut done = 0usize;
    while done < buf.len() {
        let va = rip + done as u64;
        let gpa = if paging {
            ap_va_to_gpa(hhdm, extents, vcpu, va)
        } else {
            Some(cs_base.wrapping_add(va))
        };
        let Some(gpa) = gpa else { break };
        let n = (4096 - (gpa & 4095) as usize).min(buf.len() - done);
        let Some(hpa) = extents.translate(gpa, n as u64) else {
            break;
        };
        // SAFETY: `translate` verified `n` bytes at `gpa` lie inside guest RAM mapped in HHDM.
        unsafe {
            core::ptr::copy_nonoverlapping((hhdm + hpa) as *const u8, buf[done..].as_mut_ptr(), n);
        }
        done += n;
    }
    if done == 0 { None } else { Some(buf) }
}

fn ap_vlapic_sync(ap: &mut crate::domain::ApVcpu) {
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    let now = unsafe { core::arch::x86_64::_rdtsc() };
    let last = core::mem::replace(&mut ap.vlapic_tsc, now);
    if last == 0 {
        return;
    }
    let dcr = ap.vlapic.timer_dcr;
    let shift = lapic_divide_shift(dcr);
    let delta = (tsc_to_apic_delta(now.wrapping_sub(last)) >> shift).min(u32::MAX as u64) as u32;
    if let Some(vec) = ap.vlapic.tick(delta) {
        if ap.pending_virq.is_none() {
            ap.pending_virq = Some(vec);
        } else if ap.pending_virq != Some(vec)
            && !ap.virq_backlog.contains(&vec)
            && ap.virq_backlog.len() < 8
        {
            ap.virq_backlog.push(vec);
        }
    }
}

fn ap_prepare_virq(dom: &Domain, ap: &mut crate::domain::ApVcpu) {
    use svm_defs::*;
    if ap.pending_virq.is_none() && !ap.virq_backlog.is_empty() {
        ap.pending_virq = Some(ap.virq_backlog.remove(0));
    }
    if ap.pending_virq.is_none() && ap.irq_pending.load(core::sync::atomic::Ordering::Acquire) {
        let _g = crate::domain::lock_dom(dom.id);
        if let Some(vec) = ap.vlapic.pop_irr() {
            ap.pending_virq = Some(vec);
        } else {
            ap.irq_pending
                .store(false, core::sync::atomic::Ordering::Release);
        }
    }
    let Some(vec) = ap.pending_virq else {
        return;
    };
    let mut v = ap.vcpu.view();
    if v.u32_at(OFF_EVENT_INJ) & EVENT_INJ_VALID != 0 {
        return;
    }
    let w3 = v.u32_at(OFF_INTERCEPT_W3);
    let ic = v.u32_at(OFF_INT_CTL);
    let can_take =
        v.u64_at(OFF_RFLAGS) & RFLAGS_IF != 0 && v.u32_at(OFF_INT_STATE) & INT_STATE_SHADOW == 0;
    if can_take {
        v.set_u32(OFF_INTERCEPT_W3, w3 & !W3_VINTR);
        v.set_u32(
            OFF_INT_CTL,
            ic & !(INT_CTL_V_IRQ | (0xF << INT_CTL_V_INTR_PRIO_SHIFT)),
        );
        v.set_u64(OFF_EVENT_INJ, event_inj(vec, EVT_EXT_INTR, None));
        ap.pending_virq = None;
        ap.halted = false;
    } else {
        v.set_u32(OFF_INTERCEPT_W3, w3 | W3_VINTR);
        v.set_u32(
            OFF_INT_CTL,
            ic | INT_CTL_V_IRQ | (0xF << INT_CTL_V_INTR_PRIO_SHIFT),
        );
        v.set_u32(OFF_INT_VECTOR, vec as u32);
    }
}

/// Execute secondary guest vCPU `ap_idx` concurrently on a physical host AP until `dom.ap_stop`
/// is asserted or the vCPU halts/dies (card 31.2).
pub(crate) fn run_ap_vcpu_parallel(hhdm: u64, dom_ptr: usize, ap_idx: usize) {
    use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
    // SAFETY: `dom_ptr` points to a live `Domain` pinned on `run_to_end`'s stack while
    // `ap_running_count > 0`; `ap_vcpus[ap_idx]` is exclusively owned by this host AP except
    // for cross-vCPU `vlapic.irr` / `state` accesses which are serialized by `domain::lock_dom`.
    let dom: &mut Domain = unsafe { &mut *(dom_ptr as *mut Domain) };
    let ap_ptr: *mut crate::domain::ApVcpu = &mut dom.ap_vcpus[ap_idx];
    // SAFETY: disjoint from shared device fields (`uart`, `virtio`, `pci`, `ioapic`, `pit`, `pic`)
    // and BSP's `vcpu`; cross-vCPU accesses acquire `domain::lock_dom` or `domain::lock_device`.
    let ap: &mut crate::domain::ApVcpu = unsafe { &mut *ap_ptr };

    timer_start(hhdm);
    Domain::ap_fpu_load(ap);

    loop {
        if dom.ap_stop.load(Acquire) {
            break;
        }
        ap_prepare_virq(dom, ap);
        let (asid, tlb_ctl) = crate::smp::prepare_ap_asid(ap);
        {
            let mut v = ap.vcpu.view();
            v.set_u32(svm_defs::OFF_ASID, asid);
            v.set_u32(svm_defs::OFF_TLB_CTL, tlb_ctl);
        }
        // SAFETY: SVM enabled on this AP with its own `VM_HSAVE_PA`, VMCB consistent, CPL 0.
        // Untrusted guest exits issue CPUID-gated IBPB before returning to host Rust code.
        let do_ibpb = !dom.privileged && crate::sec::ibpb_enabled();
        unsafe {
            core::arch::asm!("sti", options(nomem, nostack));
            ap.vcpu.run_with_ibpb(do_ibpb);
            core::arch::asm!("cli", options(nomem, nostack));
        }
        let (code, info1, info2) = ap.vcpu.exit_info();
        match code {
            svm_defs::EXIT_INTR => {
                // Service the pending host LAPIC timer / wakeup IPI so host EOI is sent.
                // SAFETY: IDT is loaded on this AP; vector 0x20/0x21 handlers only send EOI.
                unsafe {
                    core::arch::asm!("sti; nop; cli", options(nomem, nostack));
                }
                ap_vlapic_sync(ap);
                snd_tick(hhdm, dom);
                if dom.ap_stop.load(Acquire) {
                    break;
                }
            }
            svm_defs::EXIT_VINTR => {
                let mut v = ap.vcpu.view();
                let w3 = v.u32_at(svm_defs::OFF_INTERCEPT_W3);
                let ic = v.u32_at(svm_defs::OFF_INT_CTL);
                v.set_u32(svm_defs::OFF_INTERCEPT_W3, w3 & !svm_defs::W3_VINTR);
                v.set_u32(
                    svm_defs::OFF_INT_CTL,
                    ic & !(svm_defs::INT_CTL_V_IRQ | (0xF << svm_defs::INT_CTL_V_INTR_PRIO_SHIFT)),
                );
            }
            svm_defs::EXIT_HLT => {
                if ap.vcpu.view().u64_at(svm_defs::OFF_RFLAGS) & svm_defs::RFLAGS_IF == 0 {
                    let _g = crate::domain::lock_dom(dom.id);
                    ap.state = crate::domain::VcpuState::Halted;
                    break;
                }
                // SAFETY: NPT guests use nRIP.
                if !unsafe { ap.vcpu.advance_rip() } {
                    dom.ap_fatal.store(true, Release);
                    ap.state = crate::domain::VcpuState::Dead;
                    break;
                }
                ap.halted = true;
                let mut hlt_spins = 0u32;
                while !dom.ap_stop.load(Acquire) {
                    ap_vlapic_sync(ap);
                    if ap.pending_virq.is_some() || ap.irq_pending.load(Acquire) {
                        ap.halted = false;
                        break;
                    }
                    hlt_spins = hlt_spins.wrapping_add(1);
                    if hlt_spins & 0x3FF == 0 {
                        // Service any pending host timer/wakeup IPI so host LAPIC EOI is sent.
                        // SAFETY: IDT is loaded on this AP; vector 0x20/0x21 handlers only send EOI.
                        unsafe {
                            core::arch::asm!("sti; nop; cli", options(nomem, nostack));
                        }
                        snd_tick(hhdm, dom);
                    }
                    core::hint::spin_loop();
                }
            }
            svm_defs::EXIT_CPUID => {
                let leaf = ap.vcpu.rax() as u32;
                let sub = ap.vcpu.regs.rcx as u32;
                let mut r = crate::cpuid::emulate(leaf, sub);
                if leaf == 1 {
                    if crate::cpuid::host_xcr0() != 0 {
                        let cr4 = ap.vcpu.view().u64_at(svm_defs::OFF_CR4);
                        if cr4 & crate::cpuid::CR4_OSXSAVE != 0 {
                            r.ecx |= 1 << 27;
                        }
                    }
                    r.ebx = (r.ebx & 0x0000_FFFF)
                        | ((dom.nr_vcpus & 0xFF) << 16)
                        | ((ap.id & 0xFF) << 24);
                    if dom.nr_vcpus > 1 {
                        r.edx |= 1 << 28;
                    }
                } else if leaf == 0x8000_0008 {
                    r.ecx = (r.ecx & !0xFF) | (dom.nr_vcpus.saturating_sub(1) & 0xFF);
                }
                ap.vcpu.set_rax(r.eax as u64);
                ap.vcpu.regs.rbx = r.ebx as u64;
                ap.vcpu.regs.rcx = r.ecx as u64;
                ap.vcpu.regs.rdx = r.edx as u64;
                // SAFETY: NPT guests use nRIP.
                if !unsafe { ap.vcpu.advance_rip() } {
                    dom.ap_fatal.store(true, Release);
                    ap.state = crate::domain::VcpuState::Dead;
                    break;
                }
            }
            svm_defs::EXIT_MSR => {
                let msr = ap.vcpu.regs.rcx as u32;
                let vmcb_off = match msr {
                    crate::msr::MSR_STAR => Some(svm_defs::OFF_STAR),
                    crate::msr::MSR_LSTAR => Some(svm_defs::OFF_LSTAR),
                    crate::msr::MSR_CSTAR => Some(svm_defs::OFF_CSTAR),
                    crate::msr::MSR_SFMASK => Some(svm_defs::OFF_SFMASK),
                    crate::msr::MSR_FS_BASE => Some(svm_defs::OFF_FS + 8),
                    crate::msr::MSR_GS_BASE => Some(svm_defs::OFF_GS + 8),
                    crate::msr::MSR_KERNEL_GS_BASE => Some(svm_defs::OFF_KERNEL_GS_BASE),
                    _ => None,
                };
                if info1 == 0 {
                    let val = match msr {
                        // SAFETY: rdtsc is side-effect free at CPL 0.
                        0x10 => unsafe { core::arch::x86_64::_rdtsc() },
                        0xC000_0080 => ap.vcpu.view().u64_at(svm_defs::OFF_EFER),
                        vlapic::MSR_X2APIC_ICR => {
                            ((ap.vlapic.icr_high as u64) << 32)
                                | ((ap.vlapic.icr_low & !vlapic::ICR_DELIVERY_STATUS) as u64)
                        }
                        _ => {
                            if let Some(off) = vmcb_off {
                                ap.msrs.write_msr(msr, ap.vcpu.view().u64_at(off));
                            }
                            ap.msrs.read_msr(msr)
                        }
                    };
                    ap.vcpu.set_rax(val & 0xFFFF_FFFF);
                    ap.vcpu.regs.rdx = val >> 32;
                } else {
                    let val = (ap.vcpu.regs.rdx << 32) | (ap.vcpu.rax() & 0xFFFF_FFFF);
                    match msr {
                        0x10 => {
                            ap.vcpu.view().set_u64(
                                svm_defs::OFF_EVENT_INJ,
                                svm_defs::event_inj(13, svm_defs::EVT_EXCEPTION, Some(0)),
                            );
                            continue;
                        }
                        0xC000_0080 => {
                            const ALLOWED: u64 =
                                (1 << 0) | (1 << 8) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 14);
                            let mut v = ap.vcpu.view();
                            if val & !ALLOWED != 0 {
                                v.set_u64(
                                    svm_defs::OFF_EVENT_INJ,
                                    svm_defs::event_inj(13, svm_defs::EVT_EXCEPTION, Some(0)),
                                );
                                continue;
                            }
                            let old = v.u64_at(svm_defs::OFF_EFER);
                            v.set_u64(
                                svm_defs::OFF_EFER,
                                (val & ((1 << 0) | (1 << 8) | (1 << 11) | (1 << 14)))
                                    | (1 << 12)
                                    | (old & (1 << 10)),
                            );
                        }
                        vlapic::MSR_X2APIC_ICR => {
                            let req = ap.vlapic.x2apic_write_icr(val);
                            let _g = crate::domain::lock_dom(dom.id);
                            dom.deliver_ipi_from(ap.id, req);
                            crate::smp::kick_host_apic(hhdm, dom.last_apic_id);
                        }
                        _ => {
                            ap.msrs.write_msr(msr, val);
                            if let Some(off) = vmcb_off {
                                ap.vcpu.view().set_u64(off, val);
                            }
                        }
                    }
                }
                // SAFETY: NPT guests use nRIP.
                if !unsafe { ap.vcpu.advance_rip() } {
                    dom.ap_fatal.store(true, Release);
                    ap.state = crate::domain::VcpuState::Dead;
                    break;
                }
            }
            EXIT_XSETBV => {
                let host = crate::cpuid::host_xcr0();
                let index = ap.vcpu.regs.rcx as u32;
                let val = (ap.vcpu.rax() & 0xFFFF_FFFF) | (ap.vcpu.regs.rdx << 32);
                let mut v = ap.vcpu.view();
                if host == 0 || v.u64_at(svm_defs::OFF_CR4) & crate::cpuid::CR4_OSXSAVE == 0 {
                    v.set_u64(svm_defs::OFF_EVENT_INJ, svm_defs::event_inj(6, 3, None));
                    continue;
                }
                if (v.u32_at(svm_defs::OFF_CPL & !3) >> 24) != 0
                    || index != 0
                    || !crate::cpuid::xcr0_valid(val, host)
                {
                    v.set_u64(svm_defs::OFF_EVENT_INJ, svm_defs::event_inj(13, 3, Some(0)));
                    continue;
                }
                ap.xcr0 = val;
                // SAFETY: CR4.OSXSAVE is set on host and `val` was validated.
                unsafe { arch_x86_64::cpu::xsetbv(val) };
                // SAFETY: NPT guests use nRIP.
                if !unsafe { ap.vcpu.advance_rip() } {
                    dom.ap_fatal.store(true, Release);
                    ap.state = crate::domain::VcpuState::Dead;
                    break;
                }
            }
            svm_defs::EXIT_IOIO => {
                let io = svm_defs::IoioInfo::decode(info1, info2);
                if io.string || io.rep || io.size == 0 {
                    dom.ap_fatal.store(true, Release);
                    ap.state = crate::domain::VcpuState::Dead;
                    break;
                }
                let rax = ap.vcpu.rax();
                let mask: u64 = match io.size {
                    1 => 0xFF,
                    2 => 0xFFFF,
                    _ => 0xFFFF_FFFF,
                };
                if (crate::uart16550::UART_PORT_FIRST..=crate::uart16550::UART_PORT_LAST)
                    .contains(&io.port)
                    || matches!(
                        io.port,
                        0x20..=0x21 | 0xA0..=0xA1 | 0x40..=0x43 | 0x61 | 0x70..=0x71 | 0x80
                    )
                {
                    let v = {
                        let _dom_g = crate::domain::lock_dom(dom.id);
                        if (crate::uart16550::UART_PORT_FIRST..=crate::uart16550::UART_PORT_LAST)
                            .contains(&io.port)
                        {
                            dom.uart
                                .handle_io(dom.id, io.port, !io.is_in, (rax & mask) as u32)
                        } else if matches!(io.port, 0x20..=0x21 | 0xA0..=0xA1) {
                            dom.pic.handle_io(io.port, !io.is_in, (rax & mask) as u32)
                        } else {
                            dom.pit.handle_io(io.port, !io.is_in, (rax & mask) as u32)
                        }
                    };
                    if io.is_in {
                        let new = if io.size == 4 {
                            v as u64
                        } else {
                            (rax & !mask) | (v as u64 & mask)
                        };
                        ap.vcpu.set_rax(new);
                    }
                } else if (0x600..=0x60F).contains(&io.port) {
                    if io.is_in {
                        let v = if (0x608..=0x60B).contains(&io.port) {
                            pm_timer_read_port(io.port, mask)
                        } else {
                            mask
                        };
                        let new = if io.size == 4 { v } else { (rax & !mask) | v };
                        ap.vcpu.set_rax(new);
                    }
                } else if (crate::pci::PCI_PORT_FIRST..=crate::pci::PCI_PORT_LAST)
                    .contains(&io.port)
                {
                    let v = {
                        let _dom_g = crate::domain::lock_dom(dom.id);
                        dom.pci
                            .handle_io(io.port, io.size, io.is_in, (rax & mask) as u32)
                    };
                    if io.is_in {
                        let new = if io.size == 4 {
                            v as u64
                        } else {
                            (rax & !mask) | v as u64
                        };
                        ap.vcpu.set_rax(new);
                    }
                } else if (crate::virtio::VIRTIO_PORT_FIRST..=crate::virtio::VIRTIO_PORT_LAST)
                    .contains(&io.port)
                {
                    let (v, irq) = {
                        let _dev_g = crate::domain::lock_device(
                            dom.id,
                            crate::virtio::VirtioDevices::lock_class(io.port),
                        );
                        let ram = crate::virtio::GuestRam::new(&dom.extents, hhdm);
                        dom.virtio.handle_io(
                            dom.id,
                            dom.active_vcpu as u8,
                            io.port,
                            io.size,
                            io.is_in,
                            (rax & mask) as u32,
                            &ram,
                        )
                    };
                    if let Some(raised) = irq {
                        let gsi = if raised == crate::virtio::SND_IRQ {
                            crate::pci::SND_GSI
                        } else if raised == crate::virtio::BLK2_IRQ {
                            crate::pci::BLK2_GSI
                        } else if raised == crate::virtio::BLK3_IRQ {
                            crate::pci::COW_GSI
                        } else if raised == crate::virtio::BLK4_IRQ {
                            crate::pci::HOME_GSI
                        } else if raised == crate::virtio::VSOCK_IRQ {
                            crate::pci::VSOCK_GSI
                        } else if raised == crate::virtio::BLK_IRQ {
                            crate::pci::BLK_GSI
                        } else {
                            crate::pci::CONSOLE_GSI
                        };
                        let _dom_g = crate::domain::lock_dom(dom.id);
                        dom.raise_gsi(hhdm, gsi);
                    }
                    if io.is_in {
                        let new = if io.size == 4 {
                            v as u64
                        } else {
                            (rax & !mask) | v as u64
                        };
                        ap.vcpu.set_rax(new);
                    }
                } else if io.is_in {
                    let new = if io.size == 4 {
                        mask
                    } else {
                        (rax & !mask) | mask
                    };
                    ap.vcpu.set_rax(new);
                }
                ap.vcpu.view().set_u64(svm_defs::OFF_RIP, io.next_rip);
            }
            svm_defs::EXIT_NPF => {
                let n = svm_defs::NpfInfo::decode(info1, info2);
                let rip = ap.vcpu.view().u64_at(svm_defs::OFF_RIP);
                if (vlapic::VLAPIC_BASE_GPA..vlapic::VLAPIC_BASE_GPA + vlapic::VLAPIC_PAGE_SIZE)
                    .contains(&n.gpa)
                {
                    let off = (n.gpa - vlapic::VLAPIC_BASE_GPA) as u32;
                    let is_fast = off == vlapic::REG_EOI || off == vlapic::REG_TPR;
                    if !is_fast {
                        ap_vlapic_sync(ap);
                    }
                    let Some(buf) = ap_fetch_insn(hhdm, &dom.extents, &ap.vcpu, rip) else {
                        dom.ap_fatal.store(true, Release);
                        ap.state = crate::domain::VcpuState::Dead;
                        break;
                    };
                    let Some((op, len)) = decode_mov(&buf) else {
                        dom.ap_fatal.store(true, Release);
                        ap.state = crate::domain::VcpuState::Dead;
                        break;
                    };
                    let mut ipi = None;
                    if is_fast {
                        match op {
                            MovOp::Store { reg } => {
                                let v = ap_gpr_get(&ap.vcpu, reg) as u32;
                                if off == vlapic::REG_EOI {
                                    ap.vlapic.ack_eoi();
                                } else {
                                    ap.vlapic.tpr = v & 0xFF;
                                }
                            }
                            MovOp::StoreImm { imm } => {
                                if off == vlapic::REG_EOI {
                                    ap.vlapic.ack_eoi();
                                } else {
                                    ap.vlapic.tpr = imm & 0xFF;
                                }
                            }
                            MovOp::Load { reg } => {
                                let v = if off == vlapic::REG_TPR {
                                    ap.vlapic.tpr
                                } else {
                                    0
                                };
                                ap_gpr_set(&mut ap.vcpu, reg, v as u64);
                            }
                        }
                        FAST_APIC_EXITS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                    } else {
                        match op {
                            MovOp::Load { reg } => {
                                let v = ap.vlapic.mmio_read(off);
                                ap_gpr_set(&mut ap.vcpu, reg, v as u64);
                            }
                            MovOp::Store { reg } => {
                                let v = ap_gpr_get(&ap.vcpu, reg) as u32;
                                ipi = ap.vlapic.mmio_write_icr(off, v);
                            }
                            MovOp::StoreImm { imm } => {
                                ipi = ap.vlapic.mmio_write_icr(off, imm);
                            }
                        }
                    }
                    ap.vcpu.view().set_u64(svm_defs::OFF_RIP, rip + len);
                    if let Some(req) = ipi {
                        let _g = crate::domain::lock_dom(dom.id);
                        dom.deliver_ipi_from(ap.id, req);
                        crate::smp::kick_host_apic(hhdm, dom.last_apic_id);
                    }
                    continue;
                }
                if (ioapic::IOAPIC_BASE_GPA..ioapic::IOAPIC_BASE_GPA + ioapic::IOAPIC_PAGE_SIZE)
                    .contains(&n.gpa)
                {
                    let Some(buf) = ap_fetch_insn(hhdm, &dom.extents, &ap.vcpu, rip) else {
                        dom.ap_fatal.store(true, Release);
                        ap.state = crate::domain::VcpuState::Dead;
                        break;
                    };
                    let Some((op, len)) = decode_mov(&buf) else {
                        dom.ap_fatal.store(true, Release);
                        ap.state = crate::domain::VcpuState::Dead;
                        break;
                    };
                    let off = (n.gpa - ioapic::IOAPIC_BASE_GPA) as u32;
                    let _g = crate::domain::lock_dom(dom.id);
                    match op {
                        MovOp::Load { reg } => {
                            let v = dom.ioapic.mmio_read(off);
                            ap_gpr_set(&mut ap.vcpu, reg, v as u64);
                        }
                        MovOp::Store { reg } => {
                            let v = ap_gpr_get(&ap.vcpu, reg) as u32;
                            dom.ioapic.mmio_write(off, v);
                            reassert_level_irqs(hhdm, dom, off, v);
                        }
                        MovOp::StoreImm { imm } => {
                            dom.ioapic.mmio_write(off, imm);
                            reassert_level_irqs(hhdm, dom, off, imm);
                        }
                    }
                    ap.vcpu.view().set_u64(svm_defs::OFF_RIP, rip + len);
                    continue;
                }
                let modern_dev = if let Some(off) = dom.pci.gpu_bar4_offset(n.gpa) {
                    Some((ModernDev::Gpu, off))
                } else if let Some(off) = dom.pci.input_bar4_offset(n.gpa) {
                    Some((ModernDev::Input, off))
                } else if let Some(off) = dom.pci.input_ptr_bar4_offset(n.gpa) {
                    Some((ModernDev::InputPtr, off))
                } else if let Some(off) = dom.pci.net_bar4_offset(n.gpa) {
                    Some((ModernDev::Net, off))
                } else {
                    dom.pci
                        .snd_bar4_offset(n.gpa)
                        .map(|off| (ModernDev::Snd, off))
                };
                if let Some((dev, off)) = modern_dev {
                    let Some(buf) = ap_fetch_insn(hhdm, &dom.extents, &ap.vcpu, rip) else {
                        dom.ap_fatal.store(true, Release);
                        ap.state = crate::domain::VcpuState::Dead;
                        break;
                    };
                    let Some(insn) = virtio_modern::mmio::decode(&buf) else {
                        dom.ap_fatal.store(true, Release);
                        ap.state = crate::domain::VcpuState::Dead;
                        break;
                    };
                    match insn.access {
                        virtio_modern::mmio::Access::Load { reg, .. } => {
                            let v = {
                                let _dev_g = crate::domain::lock_device(dom.id, dev.lock_class());
                                match dev {
                                    ModernDev::Gpu => dom.virtio.gpu.mmio_read(off, insn.size),
                                    ModernDev::Input => dom.virtio.input.mmio_read(off, insn.size),
                                    ModernDev::InputPtr => {
                                        dom.virtio.input_ptr.mmio_read(off, insn.size)
                                    }
                                    ModernDev::Net => dom.virtio.net.mmio_read(off, insn.size),
                                    ModernDev::Snd => dom.virtio.snd.mmio_read(off, insn.size),
                                }
                            };
                            let new = insn.apply_load(ap_gpr_get(&ap.vcpu, reg), v);
                            ap_gpr_set(&mut ap.vcpu, reg, new);
                        }
                        access => {
                            let regval = match access {
                                virtio_modern::mmio::Access::Store { reg, .. } => {
                                    ap_gpr_get(&ap.vcpu, reg)
                                }
                                _ => 0,
                            };
                            let val = insn.store_value(regval);
                            let (raised, gsi) = {
                                let _dev_g = crate::domain::lock_device(dom.id, dev.lock_class());
                                let ram = crate::virtio::GuestRam::new(&dom.extents, hhdm);
                                match dev {
                                    ModernDev::Gpu => (
                                        dom.virtio.gpu.mmio_write(off, insn.size, val, &ram),
                                        crate::pci::GPU_GSI,
                                    ),
                                    ModernDev::Input => (
                                        {
                                            dom.virtio.input.allowed =
                                                crate::virtio::input_allowed(dom.id);
                                            dom.virtio.input.mmio_write(off, insn.size, val, &ram)
                                        },
                                        crate::pci::INPUT_GSI,
                                    ),
                                    ModernDev::InputPtr => (
                                        {
                                            dom.virtio.input_ptr.allowed =
                                                crate::virtio::input_allowed(dom.id);
                                            dom.virtio
                                                .input_ptr
                                                .mmio_write(off, insn.size, val, &ram)
                                        },
                                        crate::pci::INPUT_GSI,
                                    ),
                                    ModernDev::Net => (
                                        dom.virtio.net.mmio_write(off, insn.size, val, &ram),
                                        crate::pci::NET_GSI,
                                    ),
                                    ModernDev::Snd => (
                                        dom.virtio.snd.mmio_write(
                                            off,
                                            insn.size,
                                            val,
                                            &ram,
                                            dom.id as u16,
                                            ap.id as u8,
                                        ),
                                        crate::pci::SND_GSI,
                                    ),
                                }
                            };
                            if raised.is_some() {
                                let _dom_g = crate::domain::lock_dom(dom.id);
                                dom.raise_gsi(hhdm, gsi);
                            }
                        }
                    }
                    ap.vcpu
                        .view()
                        .set_u64(svm_defs::OFF_RIP, rip + insn.len as u64);
                    continue;
                }
                arch_x86_64::serial_println!(
                    "[npf-ap{}] gpa={:#x} present={} write={} fetch={}",
                    ap.id,
                    n.gpa,
                    n.present,
                    n.write,
                    n.fetch
                );
                dom.ap_fatal.store(true, Release);
                ap.state = crate::domain::VcpuState::Dead;
                break;
            }
            _ => {
                arch_x86_64::serial_println!(
                    "[sched] d{} ap{} fatal exit {:#x}",
                    dom.id,
                    ap.id,
                    code
                );
                dom.ap_fatal.store(true, Release);
                ap.state = crate::domain::VcpuState::Dead;
                break;
            }
        }
    }

    Domain::ap_fpu_save(ap);
    timer_stop(hhdm);
    dom.ap_running_count.fetch_sub(1, Release);
}
