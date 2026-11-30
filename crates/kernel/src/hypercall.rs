//! Hypercall dispatch (ABI: docs/ABI.md). Issued with VMMCALL; number in RAX.

use hv_abi::{Errno, Hc, HvResult};

use crate::domain::Domain;
use crate::mem3::HhdmMem;

pub enum Outcome {
    Resume,
    Yield,
    Halt,
    Fatal,
}

const MAX_CONSOLE: u64 = 256;

/// Handle a VMMCALL exit of `dom`. `hhdm` is used to read guest memory.
pub fn dispatch(hhdm: u64, dom: &mut Domain) -> Outcome {
    let cpl = dom.vcpu.view().u16_at(svm_defs::OFF_CPL) & 0xFF;
    if cpl != 0 {
        dom.vcpu.view().set_u64(
            svm_defs::OFF_EVENT_INJ,
            svm_defs::event_inj(13, svm_defs::EVT_EXCEPTION, Some(0)),
        );
        return Outcome::Resume;
    }
    let mut outcome = Outcome::Resume;
    let res: HvResult = match Hc::from_u64(dom.vcpu.rax()) {
        Some(Hc::Version) => Ok(hv_abi::version_word(
            hv_abi::ABI_VERSION,
            hv_abi::HV_VERSION,
        )),
        Some(Hc::ConsoleWrite) => console_write(hhdm, dom),
        Some(Hc::SchedYield) => {
            outcome = Outcome::Yield;
            Ok(0)
        }
        _ => Err(Errno::NoSys),
    };
    dom.vcpu.set_rax(hv_abi::encode(res) as u64);
    // SAFETY: NPT is enabled and nrips was checked, so nRIP is used (no byte decoding).
    if !unsafe { dom.vcpu.advance_rip() } {
        return Outcome::Fatal;
    }
    outcome
}

fn console_write(hhdm: u64, dom: &mut Domain) -> HvResult {
    let (gpa, len) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi);
    if len > MAX_CONSOLE {
        return Err(Errno::Inval);
    }
    let mut buf = [0u8; MAX_CONSOLE as usize];
    let buf = &mut buf[..len as usize];
    gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, gpa, buf).map_err(|_| Errno::Fault)?;
    arch_x86_64::serial_print!("[hc] (d{}) ", dom.id);
    let mut rest: &[u8] = buf;
    while !rest.is_empty() {
        match core::str::from_utf8(rest) {
            Ok(s) => {
                arch_x86_64::serial_print!("{}", s);
                break;
            }
            Err(e) => {
                let good = e.valid_up_to();
                if let Ok(s) = core::str::from_utf8(&rest[..good]) {
                    arch_x86_64::serial_print!("{}", s);
                }
                arch_x86_64::serial_print!("?");
                let bad = e.error_len().unwrap_or(rest.len() - good);
                rest = &rest[good + bad..];
            }
        }
    }
    Ok(len)
}
