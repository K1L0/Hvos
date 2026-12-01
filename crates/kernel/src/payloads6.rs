//! Batch 6 guest payloads and selftests (card 6.0). Position independent, copied to GPA 0x1000.

use core::arch::global_asm;

use arch_x86_64::svm;

use crate::domain::{Domain, Status};
use crate::hv::KernelFrames;
#[cfg(feature = "selftest-lapic")]
use crate::hypercall::Outcome;

global_asm!(
    r#"
    .section .rodata.payloads6, "a"
    .balign 16
    .global payload_spin_start
    .global payload_spin_end
payload_spin_start:
.Lspin_loop:
    jmp .Lspin_loop
payload_spin_end:
"#
);

unsafe extern "C" {
    static payload_spin_start: u8;
    static payload_spin_end: u8;
}

/// A guest that never yields: `jmp $`.
pub fn spin() -> &'static [u8] {
    // SAFETY: start/end delimit one contiguous, immutable blob emitted by the global_asm above.
    unsafe {
        let start = &raw const payload_spin_start;
        let len = &raw const payload_spin_end as usize - start as usize;
        core::slice::from_raw_parts(start, len)
    }
}

/// Card 6.0 selftest: arm the LAPIC timer, run a spinning guest that is preempted
/// by `VMEXIT_INTR`, and wait until at least 3 timer ticks were serviced.
#[cfg(feature = "selftest-lapic")]
pub fn selftest_lapic(hhdm: u64) {
    let caps = match svm::probe() {
        Ok(c) if c.npt => c,
        _ => {
            arch_x86_64::serial_println!("[npt] unsupported, skipping lapic selftest");
            return;
        }
    };
    let mut src = KernelFrames;
    if let Err(e) = svm::enable(&mut src) {
        arch_x86_64::serial_println!("[svm] lapic selftest enable failed: {:?}", e);
        return;
    }
    let mut dom = Domain::create(
        hhdm,
        caps,
        1,
        1,
        alloc::string::String::new(),
        "spin",
        spin(),
    );
    arch_x86_64::lapic::init(hhdm);
    arch_x86_64::serial_println!("[lapic] timer armed vec=0x20");
    let mut slices = 0u32;
    let mut ok = false;
    while slices < 1_000_000 {
        slices += 1;
        match crate::sched::run_slice(hhdm, &mut dom) {
            Outcome::Yield | Outcome::Resume => {}
            _ => break,
        }
        if arch_x86_64::lapic::ticks() >= 3 {
            ok = true;
            break;
        }
    }
    arch_x86_64::lapic::stop(hhdm);
    let ticks = arch_x86_64::lapic::ticks();
    dom.status = Status::Died;
    dom.destroy();
    svm::disable();
    if ok {
        arch_x86_64::serial_println!("[lapic] ticks={} slices={}", ticks, slices);
        arch_x86_64::serial_println!("[hvos] lapic selftest ok");
    } else {
        arch_x86_64::serial_println!("[hvos] lapic selftest FAILED (ticks={})", ticks);
    }
}

/// Card 6.1 selftest: a `hello` domain must finish its 3 ticks while a spinning domain
/// shares the CPU; the timer preempts the spinner.
#[cfg(feature = "selftest-preempt")]
pub fn selftest_preempt(hhdm: u64) {
    let caps = match svm::probe() {
        Ok(c) if c.npt && c.nrips => c,
        _ => {
            arch_x86_64::serial_println!("[npt] unsupported, skipping preempt selftest");
            return;
        }
    };
    let mut src = KernelFrames;
    if let Err(e) = svm::enable(&mut src) {
        arch_x86_64::serial_println!("[svm] preempt selftest enable failed: {:?}", e);
        return;
    }
    let mut doms = [
        Domain::create(
            hhdm,
            caps,
            1,
            1,
            alloc::string::String::new(),
            "hello",
            crate::payloads::hello(),
        ),
        Domain::create(
            hhdm,
            caps,
            2,
            2,
            alloc::string::String::new(),
            "spin",
            spin(),
        ),
    ];
    let slices = crate::sched::run_rr(hhdm, &mut doms, 1, 1_000_000);
    let hello_done = doms[0].status == Status::Halted;
    let spin_ready = doms[1].status == Status::Ready;
    for d in doms {
        d.destroy();
    }
    svm::disable();
    if hello_done && spin_ready {
        arch_x86_64::serial_println!("[sched] preempt slices={}", slices);
        arch_x86_64::serial_println!("[hvos] preempt selftest ok");
    } else {
        arch_x86_64::serial_println!(
            "[hvos] preempt selftest FAILED (hello_done={} spin_ready={})",
            hello_done,
            spin_ready
        );
    }
}
