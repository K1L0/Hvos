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

/// Run one domain until it yields, halts or dies.
fn run_until_switch(hhdm: u64, d: &mut Domain) -> Outcome {
    loop {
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
            svm_defs::EXIT_HLT => return Outcome::Halt,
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
