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
        arch_x86_64::serial_println!(
            "[svm] guest exception vec=13 (#GP(0) injected, vmmcall at cpl={})",
            cpl
        );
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
        Some(Hc::ConsoleRead) => console_read(hhdm, dom),
        Some(Hc::SysInfo) => sys_info(hhdm, dom),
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

/// `ConsoleRead`: rdi = guest buffer GPA, rsi = max length (<= 256). Returns bytes copied.
fn console_read(hhdm: u64, dom: &mut Domain) -> HvResult {
    let (gpa, len) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi);
    if len > MAX_CONSOLE {
        return Err(Errno::Inval);
    }
    let mut buf = [0u8; MAX_CONSOLE as usize];
    let mut n = 0;
    while n < len as usize {
        match arch_x86_64::serial::try_read_byte() {
            Some(b) => {
                buf[n] = b;
                n += 1;
            }
            None => break,
        }
    }
    if n > 0 {
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, &buf[..n])
            .map_err(|_| Errno::Fault)?;
    }
    Ok(n as u64)
}

/// `SysInfo`: rdi = guest GPA of a `hv_abi::SysInfo` buffer.
fn sys_info(hhdm: u64, dom: &mut Domain) -> HvResult {
    let gpa = dom.vcpu.regs.rdi;
    let (free, total) = {
        let guard = crate::memory::FRAMES.lock();
        match guard.as_ref() {
            Some(a) => (a.free_frames(), a.total_frames()),
            None => (0, 0),
        }
    };
    // CPUID leaf 0 is always valid; vendor string is EBX, EDX, ECX.
    let v = core::arch::x86_64::__cpuid(0);
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&v.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&v.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&v.ecx.to_le_bytes());
    let mut brand = [0u8; 48];
    // `cpu::brand` fills `brand` (NUL/space padding trimmed only in the returned str).
    let _ = arch_x86_64::cpu::brand(&mut brand);
    if let Some(p) = brand.iter().position(|b| *b == 0) {
        brand[p..].fill(0);
    }
    let info = hv_abi::SysInfo {
        abi: hv_abi::ABI_VERSION,
        hv_version: hv_abi::HV_VERSION,
        nr_cpus: 1,
        nr_domains: crate::sched::nr_domains().max(1),
        total_pages: total,
        pool_free_pages: free,
        tsc_khz: 0,
        vendor,
        _pad: 0,
        brand,
    };
    // SAFETY: `SysInfo` is `repr(C)` plain data with no padding (4*4 + 3*8 + 12 + 4 + 48 = 104 bytes).
    let bytes = unsafe {
        core::slice::from_raw_parts(
            (&raw const info).cast::<u8>(),
            core::mem::size_of::<hv_abi::SysInfo>(),
        )
    };
    gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, bytes)
        .map_err(|_| Errno::Fault)?;
    Ok(0)
}
