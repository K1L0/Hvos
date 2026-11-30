//! A domain: one guest with its own RAM, NPT and vCPU (layout of stage 3.3).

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
}

impl Domain {
    /// Build a domain with 1 MiB RAM at GPA 0, `payload` at 0x1000 and ASID = `id`.
    pub fn new(hhdm: u64, caps: svm::SvmCaps, id: u32, payload: &[u8]) -> Self {
        let (vcpu, ram_hpa, extents, npt) = crate::hv::build_guest(hhdm, caps, payload, id);
        Self {
            id,
            ram_hpa,
            extents,
            npt,
            vcpu,
            state: hv_abi::DomState::Running,
        }
    }
}
