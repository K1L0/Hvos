#![no_std]

//! Virtual xAPIC (Local APIC) register model and one-shot/periodic timer.

pub const VLAPIC_BASE_GPA: u64 = 0xFEE0_0000;
pub const VLAPIC_PAGE_SIZE: u64 = 0x1000;

pub const REG_ID: u32 = 0x020;
pub const REG_VERSION: u32 = 0x030;
pub const REG_TPR: u32 = 0x080;
pub const REG_EOI: u32 = 0x0B0;
pub const REG_SVR: u32 = 0x0F0;
pub const REG_LVT_TIMER: u32 = 0x320;
pub const REG_TIMER_ICR: u32 = 0x380;
pub const REG_TIMER_CCR: u32 = 0x390;
pub const REG_TIMER_DCR: u32 = 0x3E0;

pub const APIC_VERSION_DEFAULT: u32 = 0x0005_0014;
pub const SVR_ENABLE_BIT: u32 = 1 << 8;
pub const LVT_MASK_BIT: u32 = 1 << 16;
pub const LVT_MODE_PERIODIC: u32 = 1 << 17;

#[derive(Clone, Debug)]
pub struct Vlapic {
    pub id: u32,
    pub tpr: u32,
    pub svr: u32,
    pub lvt_timer: u32,
    pub timer_icr: u32,
    pub timer_ccr: u32,
    pub timer_dcr: u32,
    pub isr: [u32; 8],
    pub irr: [u32; 8],
}

impl Default for Vlapic {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Vlapic {
    pub const fn new(apic_id: u32) -> Self {
        Self {
            id: apic_id << 24,
            tpr: 0,
            svr: 0x0000_00FF,
            lvt_timer: LVT_MASK_BIT,
            timer_icr: 0,
            timer_ccr: 0,
            timer_dcr: 0,
            isr: [0; 8],
            irr: [0; 8],
        }
    }

    pub fn is_enabled(&self) -> bool {
        (self.svr & SVR_ENABLE_BIT) != 0
    }
}
