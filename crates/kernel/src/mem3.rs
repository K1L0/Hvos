use arch_x86_64::svm::FrameSource;
use npt::TableMem;

pub struct HostTables {
    pub hhdm: u64,
}

impl TableMem for HostTables {
    fn alloc_table(&mut self) -> Option<u64> {
        crate::hv::KernelFrames.alloc_zeroed_frame()
    }

    fn table(&mut self, pa: u64) -> &mut [u64; 512] {
        // SAFETY: Npt only requests live aligned tables allocated by this adapter; access is exclusive.
        unsafe { &mut *((self.hhdm + pa) as *mut [u64; 512]) }
    }
}

pub struct HhdmMem {
    pub hhdm: u64,
}

impl gmem::PhysMem for HhdmMem {
    fn write(&mut self, hpa: u64, data: &[u8]) {
        // SAFETY: callers bound the destination to allocated guest RAM, disjoint from the source buffer.
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), (self.hhdm + hpa) as *mut u8, data.len())
        };
    }

    fn read(&self, hpa: u64, out: &mut [u8]) {
        // SAFETY: callers bound the source to allocated guest RAM, disjoint from the output buffer.
        unsafe {
            core::ptr::copy_nonoverlapping(
                (self.hhdm + hpa) as *const u8,
                out.as_mut_ptr(),
                out.len(),
            )
        };
    }
}

pub struct GuestTables {
    hhdm: u64,
    ram_hpa: u64,
    next: u64,
}

impl GuestTables {
    pub fn new(hhdm: u64, ram_hpa: u64) -> Self {
        Self {
            hhdm,
            ram_hpa,
            next: 0x2000,
        }
    }
}

impl TableMem for GuestTables {
    fn alloc_table(&mut self) -> Option<u64> {
        if self.next >= 0x80000 {
            return None;
        }
        let gpa = self.next;
        self.next += 4096;
        // SAFETY: the pool lies within our exclusive 1 MiB guest allocation and each page is fresh.
        unsafe { core::ptr::write_bytes((self.hhdm + self.ram_hpa + gpa) as *mut u8, 0, 4096) };
        Some(gpa)
    }

    fn table(&mut self, gpa: u64) -> &mut [u64; 512] {
        // SAFETY: Npt requests aligned pages from this pool while no vCPU is using them.
        unsafe { &mut *((self.hhdm + self.ram_hpa + gpa) as *mut [u64; 512]) }
    }
}
