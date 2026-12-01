//! A domain: one guest with its own RAM, NPT and vCPU (layout of stage 3.3).

use alloc::string::String;
use arch_x86_64::svm::{self, vmcb::SvmVcpu};

pub struct Domain {
    pub id: u32,
    #[allow(dead_code)]
    pub ram_hpa: u64,
    pub extents: gmem::Extents,
    #[allow(dead_code)]
    pub npt: npt::Npt,
    pub vcpu: SvmVcpu,
    pub state: hv_abi::DomState,
    /// Shell-visible lifecycle state.
    pub status: Status,
    pub name: String,
    /// Payload name ("hello" or "npf").
    pub payload: &'static str,
    /// Every host allocation made for this domain (freed by [`Domain::destroy`]).
    pub allocs: alloc::vec::Vec<crate::mem3::Alloc>,
}

/// Shell-visible domain state.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ready,
    Halted,
    Died,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ready => "ready",
            Status::Halted => "halted",
            Status::Died => "died",
        }
    }
}

impl Domain {
    /// Build a domain with 1 MiB RAM at GPA 0, `payload` at 0x1000 and ASID = `id`.
    pub fn new(hhdm: u64, caps: svm::SvmCaps, id: u32, payload: &[u8]) -> Self {
        Self::create(hhdm, caps, id, id, String::new(), "", payload)
    }

    /// Like [`Domain::new`] with an explicit ASID, name and payload name.
    pub fn create(
        hhdm: u64,
        caps: svm::SvmCaps,
        id: u32,
        asid: u32,
        name: String,
        payload_name: &'static str,
        payload: &[u8],
    ) -> Self {
        let (vcpu, ram_hpa, extents, npt, allocs) =
            crate::hv::build_guest(hhdm, caps, payload, asid);
        Self {
            id,
            ram_hpa,
            extents,
            npt,
            vcpu,
            state: hv_abi::DomState::Running,
            status: Status::Ready,
            name,
            payload: payload_name,
            allocs,
        }
    }

    /// Free every host frame recorded for this domain.
    pub fn destroy(self) {
        crate::mem3::free_all(&self.allocs);
    }
}
