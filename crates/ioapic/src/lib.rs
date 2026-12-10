#![no_std]

//! Emulated 24-pin IOAPIC (MMIO at `0xFEC0_0000`) and a minimal dual 8259A PIC.

pub const IOAPIC_BASE_GPA: u64 = 0xFEC0_0000;
pub const IOAPIC_PAGE_SIZE: u64 = 0x1000;

/// MMIO offset of the index register.
pub const IOREGSEL: u32 = 0x00;
/// MMIO offset of the data window.
pub const IOWIN: u32 = 0x10;

pub const IOAPIC_PINS: usize = 24;
pub const IOAPIC_VERSION: u32 = 0x0017_0011;
pub const REDIR_MASK_BIT: u64 = 1 << 16;

const REG_ID: u32 = 0x00;
const REG_VER: u32 = 0x01;
const REG_ARB: u32 = 0x02;
const REG_REDIR_FIRST: u32 = 0x10;
const REG_REDIR_LAST: u32 = 0x3F;

/// Emulated IOAPIC register file.
#[derive(Debug, Clone)]
pub struct Ioapic {
    regsel: u32,
    id: u32,
    redir: [u64; IOAPIC_PINS],
}

impl Default for Ioapic {
    fn default() -> Self {
        Self::new()
    }
}

impl Ioapic {
    /// All redirection entries start masked.
    pub const fn new() -> Self {
        Self {
            regsel: 0,
            id: 0,
            redir: [REDIR_MASK_BIT; IOAPIC_PINS],
        }
    }

    pub fn mmio_read(&self, offset: u32) -> u32 {
        match offset {
            IOREGSEL => self.regsel,
            IOWIN => self.reg_read(self.regsel & 0xFF),
            _ => 0,
        }
    }

    pub fn mmio_write(&mut self, offset: u32, val: u32) {
        match offset {
            IOREGSEL => self.regsel = val & 0xFF,
            IOWIN => self.reg_write(self.regsel & 0xFF, val),
            _ => {}
        }
    }

    fn reg_read(&self, reg: u32) -> u32 {
        match reg {
            REG_ID => self.id,
            REG_VER => IOAPIC_VERSION,
            REG_ARB => 0,
            REG_REDIR_FIRST..=REG_REDIR_LAST => {
                let e = self.redir[((reg - REG_REDIR_FIRST) / 2) as usize];
                if reg & 1 == 0 {
                    e as u32
                } else {
                    (e >> 32) as u32
                }
            }
            _ => 0,
        }
    }

    fn reg_write(&mut self, reg: u32, val: u32) {
        match reg {
            REG_ID => self.id = val & 0x0F00_0000,
            REG_REDIR_FIRST..=REG_REDIR_LAST => {
                let e = &mut self.redir[((reg - REG_REDIR_FIRST) / 2) as usize];
                if reg & 1 == 0 {
                    *e = (*e & 0xFFFF_FFFF_0000_0000) | val as u64;
                } else {
                    *e = (*e & 0x0000_0000_FFFF_FFFF) | ((val as u64) << 32);
                }
            }
            _ => {} // version / arbitration are read-only
        }
    }

    /// Vector for `gsi` if its redirection entry exists and is unmasked.
    pub fn route_gsi(&self, gsi: u8) -> Option<u8> {
        let e = *self.redir.get(gsi as usize)?;
        if e & REDIR_MASK_BIT != 0 {
            return None;
        }
        Some((e & 0xFF) as u8)
    }

    /// `(vector, dest, dest_logical)` for `gsi` if its redirection entry exists and is unmasked.
    pub fn route_gsi_target(&self, gsi: u8) -> Option<(u8, u8, bool)> {
        let e = *self.redir.get(gsi as usize)?;
        if e & REDIR_MASK_BIT != 0 {
            return None;
        }
        Some((
            (e & 0xFF) as u8,
            ((e >> 56) & 0xFF) as u8,
            (e & (1 << 11)) != 0,
        ))
    }
}

/// One 8259A chip.
#[derive(Debug, Clone, Copy)]
struct Chip {
    imr: u8,
    isr: u8,
    irr: u8,
    vector_base: u8,
    /// 0 = operational, 1..=3 = expecting ICW2..ICW4.
    init_step: u8,
    need_icw4: bool,
    single: bool,
    read_isr: bool,
    auto_eoi: bool,
}

impl Chip {
    const fn new() -> Self {
        Self {
            imr: 0xFF,
            isr: 0,
            irr: 0,
            vector_base: 0,
            init_step: 0,
            need_icw4: false,
            single: false,
            read_isr: false,
            auto_eoi: false,
        }
    }

    fn io(&mut self, odd: bool, is_write: bool, val: u8) -> u8 {
        if !is_write {
            return if odd {
                self.imr
            } else if self.read_isr {
                self.isr
            } else {
                self.irr
            };
        }
        if !odd {
            if val & 0x10 != 0 {
                // ICW1: restart initialisation.
                self.imr = 0;
                self.isr = 0;
                self.irr = 0;
                self.read_isr = false;
                self.auto_eoi = false;
                self.need_icw4 = val & 1 != 0;
                self.single = val & 2 != 0;
                self.init_step = 1;
            } else if val & 0x08 != 0 {
                // OCW3: read register select.
                match val & 3 {
                    2 => self.read_isr = false,
                    3 => self.read_isr = true,
                    _ => {}
                }
            } else if val & 0x20 != 0 {
                // OCW2 EOI (non-specific, or specific when bit 6 is set).
                let bit = if val & 0x40 != 0 {
                    Some(val & 7)
                } else {
                    (self.isr != 0).then(|| self.isr.trailing_zeros() as u8)
                };
                if let Some(b) = bit {
                    self.isr &= !(1 << b);
                }
            }
            return 0;
        }
        match self.init_step {
            1 => {
                self.vector_base = val & 0xF8;
                self.init_step = if !self.single {
                    2
                } else if self.need_icw4 {
                    3
                } else {
                    0
                };
            }
            2 => self.init_step = if self.need_icw4 { 3 } else { 0 },
            3 => {
                self.auto_eoi = val & 2 != 0;
                self.init_step = 0;
            }
            _ => self.imr = val,
        }
        0
    }
}

/// Dual 8259A: master at ports `0x20..=0x21`, slave at `0xA0..=0xA1`.
#[derive(Debug, Clone, Copy)]
pub struct Pic8259 {
    master: Chip,
    slave: Chip,
}

impl Default for Pic8259 {
    fn default() -> Self {
        Self::new()
    }
}

impl Pic8259 {
    pub const fn new() -> Self {
        Self {
            master: Chip::new(),
            slave: Chip::new(),
        }
    }

    /// Handle a port access; other ports read as zero.
    pub fn handle_io(&mut self, port: u16, is_write: bool, val: u32) -> u32 {
        let v = val as u8;
        match port {
            0x20 | 0x21 => self.master.io(port & 1 != 0, is_write, v) as u32,
            0xA0 | 0xA1 => self.slave.io(port & 1 != 0, is_write, v) as u32,
            _ => 0,
        }
    }

    pub fn master_imr(&self) -> u8 {
        self.master.imr
    }

    pub fn slave_imr(&self) -> u8 {
        self.slave.imr
    }

    pub fn master_vector_base(&self) -> u8 {
        self.master.vector_base
    }

    pub fn slave_vector_base(&self) -> u8 {
        self.slave.vector_base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redir_write(io: &mut Ioapic, pin: u32, lo: u32, hi: u32) {
        io.mmio_write(IOREGSEL, 0x10 + pin * 2);
        io.mmio_write(IOWIN, lo);
        io.mmio_write(IOREGSEL, 0x11 + pin * 2);
        io.mmio_write(IOWIN, hi);
    }

    #[test]
    fn id_version_arb() {
        let mut io = Ioapic::new();
        io.mmio_write(IOREGSEL, 1);
        assert_eq!(io.mmio_read(IOREGSEL), 1);
        assert_eq!(io.mmio_read(IOWIN), 0x0017_0011);
        io.mmio_write(IOWIN, 0xFFFF_FFFF); // read-only
        assert_eq!(io.mmio_read(IOWIN), 0x0017_0011);
        io.mmio_write(IOREGSEL, 2);
        assert_eq!(io.mmio_read(IOWIN), 0);
        io.mmio_write(IOREGSEL, 0);
        io.mmio_write(IOWIN, 0x0200_0000);
        assert_eq!(io.mmio_read(IOWIN), 0x0200_0000);
    }

    #[test]
    fn redirection_defaults_masked() {
        let io = Ioapic::new();
        for pin in 0..24 {
            assert_eq!(io.route_gsi(pin), None);
        }
        let mut io = Ioapic::new();
        io.mmio_write(IOREGSEL, 0x10);
        assert_eq!(io.mmio_read(IOWIN), 1 << 16);
        io.mmio_write(IOREGSEL, 0x11);
        assert_eq!(io.mmio_read(IOWIN), 0);
    }

    #[test]
    fn redirection_program_and_readback() {
        let mut io = Ioapic::new();
        redir_write(&mut io, 4, 0x0000_0034, 0x0100_0000);
        io.mmio_write(IOREGSEL, 0x18);
        assert_eq!(io.mmio_read(IOWIN), 0x34);
        io.mmio_write(IOREGSEL, 0x19);
        assert_eq!(io.mmio_read(IOWIN), 0x0100_0000);
        // Neighbouring pins untouched.
        assert_eq!(io.route_gsi(3), None);
        assert_eq!(io.route_gsi(5), None);
        // Last pin (reg 0x3E/0x3F) is addressable.
        redir_write(&mut io, 23, 0x41, 0);
        assert_eq!(io.route_gsi(23), Some(0x41));
    }

    #[test]
    fn route_masked_vs_unmasked() {
        let mut io = Ioapic::new();
        assert_eq!(io.route_gsi(4), None);
        redir_write(&mut io, 4, 0x34, 0);
        assert_eq!(io.route_gsi(4), Some(0x34));
        redir_write(&mut io, 4, 0x34 | (1 << 16), 0);
        assert_eq!(io.route_gsi(4), None);
        assert_eq!(io.route_gsi(24), None);
        assert_eq!(io.route_gsi(255), None);
    }

    #[test]
    fn pic_icw_sequence_and_imr() {
        let mut p = Pic8259::new();
        assert_eq!(p.handle_io(0x21, false, 0), 0xFF);
        assert_eq!(p.handle_io(0xA1, false, 0), 0xFF);
        // Master: ICW1 (ICW4 needed, cascade), ICW2 = 0x20, ICW3 = 0x04, ICW4 = 0x01.
        p.handle_io(0x20, true, 0x11);
        p.handle_io(0x21, true, 0x20);
        p.handle_io(0x21, true, 0x04);
        p.handle_io(0x21, true, 0x01);
        // Slave: ICW2 = 0x28, ICW3 = 0x02, ICW4 = 0x01.
        p.handle_io(0xA0, true, 0x11);
        p.handle_io(0xA1, true, 0x28);
        p.handle_io(0xA1, true, 0x02);
        p.handle_io(0xA1, true, 0x01);
        assert_eq!(p.master_vector_base(), 0x20);
        assert_eq!(p.slave_vector_base(), 0x28);
        // ICW1 cleared the masks; following writes are IMR writes.
        assert_eq!(p.master_imr(), 0);
        p.handle_io(0x21, true, 0xFB);
        p.handle_io(0xA1, true, 0xFF);
        assert_eq!(p.handle_io(0x21, false, 0), 0xFB);
        assert_eq!(p.handle_io(0xA1, false, 0), 0xFF);
        assert_eq!(p.master_vector_base(), 0x20);
    }

    #[test]
    fn pic_icw_without_icw4_and_single() {
        let mut p = Pic8259::new();
        p.handle_io(0x20, true, 0x12); // single, no ICW4
        p.handle_io(0x21, true, 0x30);
        assert_eq!(p.master_vector_base(), 0x30);
        p.handle_io(0x21, true, 0x5A); // IMR
        assert_eq!(p.master_imr(), 0x5A);
    }

    #[test]
    fn pic_ocw2_ocw3() {
        let mut p = Pic8259::new();
        p.handle_io(0x20, true, 0x11);
        p.handle_io(0x21, true, 0x20);
        p.handle_io(0x21, true, 0x04);
        p.handle_io(0x21, true, 0x01);
        // EOI and OCW3 writes must not disturb IMR or the init state.
        p.handle_io(0x21, true, 0x0F);
        p.handle_io(0x20, true, 0x20);
        p.handle_io(0x20, true, 0x63);
        p.handle_io(0x20, true, 0x0B); // read ISR
        assert_eq!(p.handle_io(0x20, false, 0), 0);
        p.handle_io(0x20, true, 0x0A); // read IRR
        assert_eq!(p.handle_io(0x20, false, 0), 0);
        assert_eq!(p.handle_io(0x21, false, 0), 0x0F);
    }
}
