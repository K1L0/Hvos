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

    fn lvt_vector(&self) -> u8 {
        (self.lvt_timer & 0xFF) as u8
    }

    fn is_periodic(&self) -> bool {
        (self.lvt_timer >> 17) & 3 == 1
    }

    pub fn mmio_read(&self, offset: u32) -> u32 {
        match offset {
            REG_ID => self.id,
            REG_VERSION => APIC_VERSION_DEFAULT,
            REG_TPR => self.tpr,
            REG_SVR => self.svr,
            REG_LVT_TIMER => self.lvt_timer,
            REG_TIMER_ICR => self.timer_icr,
            REG_TIMER_CCR => self.timer_ccr,
            REG_TIMER_DCR => self.timer_dcr,
            0x100..=0x170 if offset & 0xF == 0 => self.isr[((offset - 0x100) >> 4) as usize],
            0x200..=0x270 if offset & 0xF == 0 => self.irr[((offset - 0x200) >> 4) as usize],
            _ => 0,
        }
    }

    pub fn mmio_write(&mut self, offset: u32, val: u32) {
        match offset {
            REG_ID => self.id = val & 0xFF00_0000,
            REG_TPR => self.tpr = val & 0xFF,
            REG_EOI => self.ack_eoi(),
            REG_SVR => self.svr = val,
            REG_LVT_TIMER => self.lvt_timer = val,
            REG_TIMER_ICR => {
                self.timer_icr = val;
                self.timer_ccr = val;
            }
            REG_TIMER_DCR => self.timer_dcr = val,
            _ => {}
        }
    }

    /// Advance the timer by `delta` counts. Returns the vector to deliver, if any.
    pub fn tick(&mut self, delta: u32) -> Option<u8> {
        if !self.is_enabled() || self.timer_ccr == 0 {
            return None;
        }
        self.timer_ccr = self.timer_ccr.saturating_sub(delta);
        if self.timer_ccr != 0 {
            return None;
        }
        if self.is_periodic() {
            self.timer_ccr = self.timer_icr;
        }
        if self.lvt_timer & LVT_MASK_BIT == 0 {
            let vec = self.lvt_vector();
            self.isr[(vec >> 5) as usize] |= 1 << (vec & 31);
            Some(vec)
        } else {
            None
        }
    }

    /// Clear the highest set bit in ISR.
    pub fn ack_eoi(&mut self) {
        for i in (0..8).rev() {
            if self.isr[i] != 0 {
                let bit = 31 - self.isr[i].leading_zeros();
                self.isr[i] &= !(1 << bit);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled(lvt: u32, icr: u32) -> Vlapic {
        let mut v = Vlapic::new(0);
        v.mmio_write(REG_SVR, 0x1FF);
        v.mmio_write(REG_LVT_TIMER, lvt);
        v.mmio_write(REG_TIMER_ICR, icr);
        v
    }

    #[test]
    fn periodic_fires_and_reloads() {
        let mut v = enabled(0x20 | LVT_MODE_PERIODIC, 10);
        assert_eq!(v.tick(4), None);
        assert_eq!(v.tick(6), Some(0x20));
        assert_eq!(v.timer_ccr, 10);
        assert_eq!(v.tick(100), Some(0x20));
        assert_eq!(v.mmio_read(0x100 + 0x10), 0x1);
    }

    #[test]
    fn one_shot_stops_at_zero() {
        let mut v = enabled(0x30, 5);
        assert_eq!(v.tick(5), Some(0x30));
        assert_eq!(v.timer_ccr, 0);
        assert_eq!(v.tick(5), None);
    }

    #[test]
    fn masked_suppresses_delivery() {
        let mut v = enabled(0x20 | LVT_MASK_BIT | LVT_MODE_PERIODIC, 3);
        assert_eq!(v.tick(3), None);
        assert_eq!(v.timer_ccr, 3);
        assert_eq!(v.isr, [0; 8]);
    }

    #[test]
    fn eoi_clears_highest_isr_bit() {
        let mut v = Vlapic::new(0);
        v.isr[1] = 0b11;
        v.isr[3] = 0b101;
        v.mmio_write(REG_EOI, 0);
        assert_eq!(v.isr[3], 0b001);
        v.ack_eoi();
        assert_eq!(v.isr[3], 0);
        v.ack_eoi();
        assert_eq!(v.isr[1], 0b01);
    }

    #[test]
    fn register_reads() {
        let v = Vlapic::new(2);
        assert_eq!(v.mmio_read(REG_ID), 2 << 24);
        assert_eq!(v.mmio_read(REG_VERSION), 0x0005_0014);
        assert_eq!(v.mmio_read(REG_LVT_TIMER), LVT_MASK_BIT);
        assert_eq!(v.mmio_read(0x270), 0);
    }
}
