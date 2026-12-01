//! Cooperative round-robin scheduler over domains, in id order.

use crate::domain::{Domain, Status};
use crate::hypercall::{self, Outcome};

const MAX_DOMAINS: usize = 8;

static NR_DOMAINS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Number of live (not died) domains seen by the most recent scheduler run.
pub fn nr_domains() -> u32 {
    NR_DOMAINS.load(core::sync::atomic::Ordering::Relaxed)
}

static TIMER_DEPTH: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static PREEMPTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Start the host LAPIC timer (nested calls share one running timer).
fn timer_start(hhdm: u64) {
    use core::sync::atomic::Ordering::Relaxed;
    if TIMER_DEPTH.fetch_add(1, Relaxed) == 0 {
        arch_x86_64::lapic::init(hhdm);
    }
}

/// Stop the host LAPIC timer once the outermost scheduler loop ends.
fn timer_stop(hhdm: u64) {
    use core::sync::atomic::Ordering::Relaxed;
    if TIMER_DEPTH.fetch_sub(1, Relaxed) == 1 {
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

/// Run one domain to completion (yields just continue it); records `Halted` or `Died`.
/// With `max_preempts = Some(n)`, give up after `n` timer-preempted slices and leave the
/// domain `Ready` (returns false); otherwise returns true once it halted or died.
pub(crate) fn run_to_end(hhdm: u64, d: &mut Domain, max_preempts: Option<u32>) -> bool {
    use core::sync::atomic::Ordering::Relaxed;
    timer_start(hhdm);
    let mut preempts = 0u32;
    let finished = loop {
        PREEMPTED.store(false, Relaxed);
        match run_until_switch(hhdm, d) {
            Outcome::Yield | Outcome::Resume => {
                if PREEMPTED.swap(false, Relaxed) {
                    preempts += 1;
                    if max_preempts.is_some_and(|m| preempts >= m) {
                        break false;
                    }
                }
            }
            Outcome::Halt => {
                d.state = hv_abi::DomState::Dying;
                d.status = Status::Halted;
                break true;
            }
            Outcome::Fatal => {
                arch_x86_64::serial_println!("[sched] d{} died: fatal exit", d.id);
                d.state = hv_abi::DomState::Dying;
                d.status = Status::Died;
                break true;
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

/// Deliver `d.pending_virq` before `VMRUN`: inject through EVENT_INJ when the guest can take
/// an interrupt now, otherwise arm `V_IRQ` + the VINTR intercept so it exits at `sti`.
pub(crate) fn prepare_virq(d: &mut Domain) {
    use svm_defs::*;
    let Some(vec) = d.pending_virq else {
        return;
    };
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
    loop {
        prepare_virq(d);
        d.vcpu.view().set_u32(svm_defs::OFF_TLB_CTL, 1);
        // SAFETY: SVM enabled, VMCB consistent, CPL 0. Host IF=1 is required for
        // V_INTR_MASKING to allow physical LAPIC timer preemption (VMEXIT_INTR).
        unsafe {
            core::arch::asm!("sti", options(nomem, nostack));
            d.vcpu.run();
            core::arch::asm!("cli", options(nomem, nostack));
        }
        let (code, info1, info2) = d.vcpu.exit_info();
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
                    || matches!(io.port, 0x20..=0x21 | 0xA0..=0xA1 | 0x40..=0x43 | 0x61 | 0x80)
                {
                    if io.string || io.rep || io.size == 0 {
                        arch_x86_64::serial_println!("[p3] unexpected exit {:#x}", code);
                        return Outcome::Fatal;
                    }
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
                    } else {
                        0 // legacy ISA stub: reads 0, writes ignored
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
                if !(is_pci || is_virtio) || io.string || io.rep || io.size == 0 {
                    arch_x86_64::serial_println!("[p3] unexpected exit {:#x}", code);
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
                    let total = d.extents.total_bytes();
                    // Guest RAM is one contiguous extent at GPA 0 (`ram_hpa`).
                    let ram: &mut [u8] = match d.extents.translate(0, total) {
                        // SAFETY: the extent was allocated for this domain and is mapped in the
                        // HHDM; no other reference to it is live while the guest is stopped in
                        // this IOIO exit (single CPU).
                        Some(hpa) => unsafe {
                            core::slice::from_raw_parts_mut((hhdm + hpa) as *mut u8, total as usize)
                        },
                        None => &mut [],
                    };
                    let (v, irq) = d
                        .virtio
                        .handle_io(d.id, io.port, io.size, io.is_in, data, ram);
                    if irq.is_some() {
                        d.pending_virq = irq;
                    }
                    v
                } else {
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
                PREEMPTED.store(true, core::sync::atomic::Ordering::Relaxed);
                return Outcome::Yield;
            }
            svm_defs::EXIT_CPUID => match crate::cpuid::handle_cpuid(d) {
                Outcome::Resume => continue,
                o => return o,
            },
            svm_defs::EXIT_MSR => match crate::cpuid::handle_msr(d, info1) {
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
                    return Outcome::Halt;
                }
                // SAFETY: NPT guests need nRIP; advance_rip refuses the unsafe fallback then.
                if !unsafe { d.vcpu.advance_rip() } {
                    return Outcome::Fatal;
                }
                if d.pending_virq.is_some() {
                    continue; // prepare_virq injects on the next iteration
                }
                d.halted = true;
                return Outcome::Yield;
            }
            svm_defs::EXIT_SHUTDOWN => {
                arch_x86_64::serial_println!(
                    "[sched] d{} died: guest shutdown (triple fault)",
                    d.id
                );
                return Outcome::Fatal;
            }
            svm_defs::EXIT_NPF => {
                let n = svm_defs::NpfInfo::decode(info1, info2);
                arch_x86_64::serial_println!(
                    "[npf] gpa={:#x} present={} write={} fetch={}",
                    n.gpa,
                    n.present,
                    n.write,
                    n.fetch
                );
                return Outcome::Fatal;
            }
            _ => {
                arch_x86_64::serial_println!("[p3] unexpected exit {:#x}", code);
                return Outcome::Fatal;
            }
        }
    }
}
