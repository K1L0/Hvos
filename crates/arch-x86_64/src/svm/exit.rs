//! SVM `#VMEXIT` handling: decode the exit code and advance the guest.
//!
//! `handle_exit` reads the exit code and info from the VMCB, emulates the
//! handful of exits this batch supports (CPUID, VMMCALL, HLT), and reports
//! the rest as `Fatal`. The guest's RAX lives in the VMCB (`OFF_RAX`); the
//! other GPRs live in `self.regs`.

use core::arch::x86_64::__cpuid_count;

use svm_defs as defs;

use super::vmcb::SvmVcpu;

/// What the run loop should do after an exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Resume the guest (the exit was fully handled).
    Resume,
    /// The guest finished; stop the run loop.
    Halt,
    /// The guest died or hit an unhandled exit; stop and report.
    Fatal,
}

impl SvmVcpu {
    /// Handle the most recent `#VMEXIT` and return the action for the run loop.
    ///
    /// Reads the exit code and info from the VMCB, emulates the supported
    /// exits (CPUID, VMMCALL, HLT), and reports the rest as `Fatal`.
    ///
    /// # Safety
    ///
    /// The caller must ensure a `VMRUN` has just returned (so the VMCB holds a
    /// valid exit code), that SVM is enabled, and that we are at CPL 0.
    pub unsafe fn handle_exit(&mut self) -> Action {
        let code = defs::normalize_exit_code(self.view().u64_at(defs::OFF_EXIT_CODE));
        match code {
            defs::EXIT_CPUID => self.handle_cpuid(),
            defs::EXIT_VMMCALL => self.handle_vmmcall(),
            defs::EXIT_HLT => {
                crate::serial_println!("[svm] exit HLT: guest finished");
                Action::Halt
            }
            _ if defs::exception_vector(code).is_some() => {
                let vec = defs::exception_vector(code).unwrap();
                let info1 = self.view().u64_at(defs::OFF_EXIT_INFO1);
                let info2 = self.view().u64_at(defs::OFF_EXIT_INFO2);
                let rip = self.view().u64_at(defs::OFF_RIP);
                crate::serial_println!(
                    "[svm] guest exception vec={} err={:#x} addr={:#x} rip={:#x}",
                    vec,
                    info1,
                    info2,
                    rip
                );
                Action::Fatal
            }
            defs::EXIT_SHUTDOWN => {
                let rip = self.view().u64_at(defs::OFF_RIP);
                crate::serial_println!("[svm] guest triple fault rip={:#x}", rip);
                Action::Fatal
            }
            defs::EXIT_INVALID => {
                crate::serial_println!("[svm] VMEXIT_INVALID (VMRUN rejected the VMCB)");
                Action::Fatal
            }
            _ => {
                let info1 = self.view().u64_at(defs::OFF_EXIT_INFO1);
                let info2 = self.view().u64_at(defs::OFF_EXIT_INFO2);
                let rip = self.view().u64_at(defs::OFF_RIP);
                crate::serial_println!(
                    "[svm] UNHANDLED exit={:#x} ({}) info1={:#x} info2={:#x} rip={:#x}",
                    code,
                    defs::exit_name(code),
                    info1,
                    info2,
                    rip
                );
                Action::Fatal
            }
        }
    }

    /// Emulate a guest `CPUID` and advance the RIP.
    fn handle_cpuid(&mut self) -> Action {
        let leaf = self.view().u64_at(defs::OFF_RAX) as u32;
        let sub = self.regs.rcx as u32;
        let (eax, ebx, ecx, edx) = if leaf == 0x4000_0000 {
            // Hypervisor identification: advertise "HVOS".
            let hv = u32::from_le_bytes(*b"HVOS");
            (0x4000_0001, hv, hv, hv)
        } else if leaf == 1 {
            let r = __cpuid_count(1, sub);
            // Set ECX bit 31 (hypervisor present), clear ECX bit 5 (VMX).
            let ecx = (r.ecx | (1 << 31)) & !(1 << 5);
            (r.eax, r.ebx, ecx, r.edx)
        } else if leaf == 0x8000_0001 {
            let r = __cpuid_count(0x8000_0001, sub);
            // Clear ECX bit 2 (hide SVM).
            let ecx = r.ecx & !(1 << 2);
            (r.eax, r.ebx, ecx, r.edx)
        } else {
            let r = __cpuid_count(leaf, sub);
            (r.eax, r.ebx, r.ecx, r.edx)
        };

        // Write eax into the VMCB RAX (zero-extended); ebx/ecx/edx into regs.
        self.view().set_u64(defs::OFF_RAX, eax as u64);
        self.regs.rbx = ebx as u64;
        self.regs.rcx = ecx as u64;
        self.regs.rdx = edx as u64;

        crate::serial_println!("[svm] exit CPUID leaf={:#x}", leaf);
        // SAFETY: Phase 2 guests share the host mappings (no NPT), which is the
        // only case the byte-decoding fallback relies on.
        if !unsafe { self.advance_rip() } {
            return Action::Fatal;
        }
        Action::Resume
    }

    /// Emulate a guest `VMMCALL` and advance the RIP.
    fn handle_vmmcall(&mut self) -> Action {
        let nr = self.view().u64_at(defs::OFF_RAX);
        crate::serial_println!("[svm] exit VMMCALL nr={}", nr);
        self.view().set_u64(defs::OFF_RAX, 0);
        // SAFETY: Phase 2 guests share the host mappings (no NPT), which is the
        // only case the byte-decoding fallback relies on.
        if !unsafe { self.advance_rip() } {
            return Action::Fatal;
        }
        Action::Resume
    }

    /// Advance the guest RIP past the instruction that caused the exit.
    ///
    /// Uses `nRIP` when available (`caps.nrips` and `OFF_NEXT_RIP != 0`);
    /// otherwise decodes the instruction length from the guest bytes at the
    /// current RIP. Returns `false` (and prints the failing bytes) when the
    /// length cannot be determined.
    ///
    /// # Safety
    ///
    /// Without a valid `nRIP` the fallback dereferences the guest RIP as a host
    /// virtual address; it is refused when nested paging is enabled.
    pub unsafe fn advance_rip(&mut self) -> bool {
        let cur_rip = self.view().u64_at(defs::OFF_RIP);
        if self.caps.nrips {
            let next = self.view().u64_at(defs::OFF_NEXT_RIP);
            if next != 0 {
                self.view().set_u64(defs::OFF_RIP, next);
                return true;
            }
        }
        if self.view().u64_at(defs::OFF_NESTED_CTL) & defs::NESTED_CTL_NP_ENABLE != 0 {
            crate::serial_println!("[svm] advance_rip needs nRIP under NPT rip={:#x}", cur_rip);
            return false;
        }
        // Read up to 3 guest bytes at the current RIP. The guest shares the
        // host page tables, so `cur_rip` is a valid host virtual address.
        let ptr = cur_rip as *const u8;
        let mut bytes = [0u8; 3];
        unsafe {
            // SAFETY: `cur_rip` is the guest RIP, which (with no NPT) is a
            // valid host virtual address into the guest's code. Reading 3
            // bytes is well-defined because the guest code is in mapped memory.
            for i in 0..3 {
                bytes[i] = *ptr.add(i);
            }
        }
        match defs::insn_len_fallback(&bytes) {
            Some(len) => {
                self.view().set_u64(defs::OFF_RIP, cur_rip + len);
                true
            }
            None => {
                crate::serial_println!(
                    "[svm] advance_rip failed: bytes={:02x} {:02x} {:02x} rip={:#x}",
                    bytes[0],
                    bytes[1],
                    bytes[2],
                    cur_rip
                );
                false
            }
        }
    }
}
