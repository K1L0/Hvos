#![no_std]

//! Virtual xAPIC (Local APIC) register model and one-shot/periodic timer.

pub const VLAPIC_BASE_GPA: u64 = 0xFEE0_0000;
pub const VLAPIC_PAGE_SIZE: u64 = 0x1000;

pub const REG_ID: u32 = 0x020;
pub const REG_VERSION: u32 = 0x030;
pub const REG_TPR: u32 = 0x080;
pub const REG_EOI: u32 = 0x0B0;
pub const REG_LDR: u32 = 0x0D0;
pub const REG_DFR: u32 = 0x0E0;
pub const REG_SVR: u32 = 0x0F0;
pub const REG_ICR_LOW: u32 = 0x300;
pub const REG_ICR_HIGH: u32 = 0x310;
pub const REG_LVT_TIMER: u32 = 0x320;
pub const REG_TIMER_ICR: u32 = 0x380;
pub const REG_TIMER_CCR: u32 = 0x390;
pub const REG_TIMER_DCR: u32 = 0x3E0;

/// x2APIC ICR MSR (`0x830`, 64-bit write: low 32 = ICR_LOW, high 32 = dest APIC ID).
pub const MSR_X2APIC_ICR: u32 = 0x830;

/// ICR delivery modes (bits 10:8 of `ICR_LOW`).
pub const DELIVERY_FIXED: u8 = 0b000;
pub const DELIVERY_INIT: u8 = 0b101;
pub const DELIVERY_STARTUP: u8 = 0b110;

/// ICR destination shorthands (bits 19:18 of `ICR_LOW`).
pub const SHORTHAND_NONE: u8 = 0b00;
pub const SHORTHAND_SELF: u8 = 0b01;
pub const SHORTHAND_ALL_INCL_SELF: u8 = 0b10;
pub const SHORTHAND_ALL_EXCL_SELF: u8 = 0b11;

pub const APIC_VERSION_DEFAULT: u32 = 0x0005_0014;
pub const SVR_ENABLE_BIT: u32 = 1 << 8;
pub const LVT_MASK_BIT: u32 = 1 << 16;
pub const LVT_MODE_PERIODIC: u32 = 1 << 17;
/// ICR_LOW bit 12: Delivery Status (0 = Idle).
pub const ICR_DELIVERY_STATUS: u32 = 1 << 12;

/// Decoded IPI request produced by a guest write to xAPIC `ICR_LOW` (`0x300`) or x2APIC `MSR 0x830`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpiRequest {
    pub vector: u8,
    pub delivery_mode: u8,
    pub dest_logical: bool,
    pub level_assert: bool,
    pub shorthand: u8,
    pub dest_apic_id: u32,
}

#[derive(Clone, Debug)]
pub struct Vlapic {
    pub id: u32,
    pub tpr: u32,
    pub ldr: u32,
    pub dfr: u32,
    pub svr: u32,
    pub icr_low: u32,
    pub icr_high: u32,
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
            ldr: 0,
            dfr: 0xFFFF_FFFF,
            svr: 0x0000_00FF,
            icr_low: 0,
            icr_high: 0,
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
            REG_LDR => self.ldr,
            REG_DFR => self.dfr,
            REG_SVR => self.svr,
            REG_ICR_LOW => self.icr_low & !ICR_DELIVERY_STATUS,
            REG_ICR_HIGH => self.icr_high,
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
            REG_LDR => self.ldr = val & 0xFF00_0000,
            REG_DFR => self.dfr = val | 0x0FFF_FFFF,
            REG_SVR => self.svr = val,
            REG_ICR_LOW => self.icr_low = val & !ICR_DELIVERY_STATUS,
            REG_ICR_HIGH => self.icr_high = val,
            REG_LVT_TIMER => self.lvt_timer = val,
            REG_TIMER_ICR => {
                self.timer_icr = val;
                self.timer_ccr = val;
            }
            REG_TIMER_DCR => self.timer_dcr = val,
            _ => {}
        }
    }

    /// Write an xAPIC MMIO register, returning a decoded [`IpiRequest`] when `offset == REG_ICR_LOW`.
    pub fn mmio_write_icr(&mut self, offset: u32, val: u32) -> Option<IpiRequest> {
        self.mmio_write(offset, val);
        if offset == REG_ICR_LOW {
            Some(IpiRequest {
                vector: (val & 0xFF) as u8,
                delivery_mode: ((val >> 8) & 0x7) as u8,
                dest_logical: (val & (1 << 11)) != 0,
                level_assert: (val & (1 << 14)) != 0,
                shorthand: ((val >> 18) & 0x3) as u8,
                dest_apic_id: self.icr_high >> 24,
            })
        } else {
            None
        }
    }

    /// Handle a 64-bit x2APIC `MSR_X2APIC_ICR` (`0x830`) write (low 32 = ICR_LOW, high 32 = dest APIC ID).
    pub fn x2apic_write_icr(&mut self, val: u64) -> IpiRequest {
        let low = val as u32;
        let high = (val >> 32) as u32;
        self.icr_low = low & !ICR_DELIVERY_STATUS;
        self.icr_high = high;
        IpiRequest {
            vector: (low & 0xFF) as u8,
            delivery_mode: ((low >> 8) & 0x7) as u8,
            dest_logical: (low & (1 << 11)) != 0,
            level_assert: (low & (1 << 14)) != 0,
            shorthand: ((low >> 18) & 0x3) as u8,
            dest_apic_id: high,
        }
    }

    /// Latch `vec` into this vLAPIC's Interrupt Request Register (IRR).
    pub fn set_irr(&mut self, vec: u8) {
        self.irr[(vec >> 5) as usize] |= 1 << (vec & 31);
    }

    /// Pop the highest pending vector from IRR, move it to ISR, and return it for `EVENTINJ`.
    pub fn pop_irr(&mut self) -> Option<u8> {
        for i in (0..8).rev() {
            if self.irr[i] != 0 {
                let bit = 31 - self.irr[i].leading_zeros();
                self.irr[i] &= !(1 << bit);
                self.isr[i] |= 1 << bit;
                return Some(((i as u8) << 5) | (bit as u8));
            }
        }
        None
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

    #[test]
    fn icr_init_sipi_and_fixed_mmio() {
        let mut v = Vlapic::new(0);
        assert_eq!(v.mmio_write_icr(REG_ICR_HIGH, 1 << 24), None);
        let init = v.mmio_write_icr(REG_ICR_LOW, 0x0000_4500).unwrap();
        assert_eq!(init.delivery_mode, DELIVERY_INIT);
        assert_eq!(init.dest_apic_id, 1);
        assert!(init.level_assert);

        let sipi = v.mmio_write_icr(REG_ICR_LOW, 0x0000_4608).unwrap();
        assert_eq!(sipi.delivery_mode, DELIVERY_STARTUP);
        assert_eq!(sipi.vector, 0x08);
        assert_eq!(sipi.dest_apic_id, 1);
        assert_eq!(v.mmio_read(REG_ICR_LOW) & ICR_DELIVERY_STATUS, 0);

        assert_eq!(v.mmio_write_icr(REG_ICR_HIGH, 0), None);
        let fixed = v.mmio_write_icr(REG_ICR_LOW, 0x0000_4041).unwrap();
        assert_eq!(fixed.delivery_mode, DELIVERY_FIXED);
        assert_eq!(fixed.vector, 0x41);
        assert_eq!(fixed.dest_apic_id, 0);
    }

    #[test]
    fn icr_x2apic_msr_and_irr() {
        let mut v = Vlapic::new(1);
        let req = v.x2apic_write_icr((2u64 << 32) | 0x0000_4041);
        assert_eq!(req.delivery_mode, DELIVERY_FIXED);
        assert_eq!(req.vector, 0x41);
        assert_eq!(req.dest_apic_id, 2);
        assert_eq!(req.shorthand, SHORTHAND_NONE);

        v.set_irr(0x41);
        assert_eq!(v.mmio_read(0x200 + 0x20), 1 << 1);
        assert_eq!(v.pop_irr(), Some(0x41));
        assert_eq!(v.mmio_read(0x200 + 0x20), 0);
        assert_eq!(v.mmio_read(0x100 + 0x20), 1 << 1);
        v.ack_eoi();
        assert_eq!(v.mmio_read(0x100 + 0x20), 0);
    }
}
