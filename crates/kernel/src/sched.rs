//! Cooperative round-robin scheduler over domains, in id order.

use crate::domain::Domain;
use crate::hypercall::{self, Outcome};

const MAX_DOMAINS: usize = 8;

/// Run until every domain has finished or died.
pub fn run(hhdm: u64, doms: &mut [Domain]) {
    let mut alive = [true; MAX_DOMAINS];
    assert!(doms.len() <= MAX_DOMAINS);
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
                    alive[i] = false;
                }
                Outcome::Fatal => {
                    arch_x86_64::serial_println!("[sched] d{} died: fatal exit", d.id);
                    d.state = hv_abi::DomState::Dying;
                    alive[i] = false;
                }
            }
        }
        if !any {
            break;
        }
    }
    arch_x86_64::serial_println!("[hvos] scheduler: all domains finished");
}

/// Run one domain until it yields, halts or dies.
fn run_until_switch(hhdm: u64, d: &mut Domain) -> Outcome {
    loop {
        d.vcpu.view().set_u32(svm_defs::OFF_TLB_CTL, 1);
        // SAFETY: SVM enabled, VMCB consistent, CPL 0.
        unsafe { d.vcpu.run() };
        let (code, _, _) = d.vcpu.exit_info();
        match code {
            svm_defs::EXIT_VMMCALL => match hypercall::dispatch(hhdm, d) {
                Outcome::Resume => continue,
                o => return o,
            },
            svm_defs::EXIT_HLT => return Outcome::Halt,
            _ => {
                arch_x86_64::serial_println!("[p3] unexpected exit {:#x}", code);
                return Outcome::Fatal;
            }
        }
    }
}
