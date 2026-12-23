//! Per-domain emulated 16550A UART on COM1 (ports 0x3F8..=0x3FF).
//!
//! Transmit-only in practice: bytes written to THR are printed immediately on
//! the hypervisor serial console as `[linux-ttyS0] (d<id>) <line>` (prefix opens each line).

/// First and last port of COM1.
pub const UART_PORT_FIRST: u16 = 0x3F8;
pub const UART_PORT_LAST: u16 = 0x3FF;

pub struct Uart16550 {
    pub ier: u8,
    pub fcr: u8,
    pub lcr: u8,
    pub mcr: u8,
    pub scr: u8,
    pub dll: u8,
    pub dlm: u8,
    rx: [u8; 32],
    rx_len: usize,
    tx_seen: bool,
    /// Transmit-holding-register-empty interrupt waiting to be reported in IIR.
    thre_pending: bool,
    /// A `[linux-ttyS0]` line has been opened and not yet terminated (single-core byte-immediate mode).
    mid_line: bool,
    /// Line buffer used under SMP (`online_cpus() > 1`) so concurrent APs emit atomic lines.
    line: [u8; 256],
    line_len: usize,
    /// Last non-empty line emitted on `ttyS0` (for bare-metal exit diagnostics).
    last_line: [u8; 160],
    last_len: usize,
    /// Last high-signal exit/error/OOM/signal line emitted on `ttyS0` (never clobbered by poweroff).
    diag_line: [u8; 160],
    diag_len: usize,
}

impl Uart16550 {
    pub const fn new() -> Self {
        Self {
            ier: 0,
            fcr: 0,
            lcr: 0,
            mcr: 0,
            scr: 0,
            dll: 0,
            dlm: 0,
            rx: [0; 32],
            rx_len: 0,
            tx_seen: false,
            thre_pending: false,
            mid_line: false,
            line: [0; 256],
            line_len: 0,
            last_line: [0; 160],
            last_len: 0,
            diag_line: [0; 160],
            diag_len: 0,
        }
    }

    /// Last high-signal `ttyS0` diagnostic line (or the last non-empty line if none matched).
    pub fn diag_summary(&self) -> &str {
        if self.diag_len > 0 {
            core::str::from_utf8(&self.diag_line[..self.diag_len]).unwrap_or("")
        } else if self.last_len > 0 {
            core::str::from_utf8(&self.last_line[..self.last_len]).unwrap_or("")
        } else {
            ""
        }
    }

    fn capture_line(&mut self) {
        let raw = core::str::from_utf8(&self.line[..self.line_len]).unwrap_or("");
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let b = trimmed.as_bytes();
        let n = b.len().min(self.last_line.len());
        self.last_line[..n].copy_from_slice(&b[..n]);
        self.last_len = n;
        let is_diag = trimmed.contains("HVOS_DOOM_EXIT")
            || trimmed.contains("HVOS_FBDOOM_FAIL")
            || trimmed.contains("HVOS_REAL_XFCE_FAIL")
            || trimmed.contains("I_Error")
            || trimmed.contains("Error:")
            || trimmed.contains("error:")
            || trimmed.contains("Out of memory")
            || trimmed.contains("oom-killer")
            || trimmed.contains("Killed")
            || trimmed.contains("segfault")
            || trimmed.contains("general protection")
            || trimmed.contains("divide error")
            || trimmed.contains("traps:")
            || trimmed.contains("Z_Malloc")
            || trimmed.contains("visplane")
            || trimmed.contains("drawsegs")
            || trimmed.contains("opening overflow")
            || trimmed.contains("Bad sfx")
            || trimmed.contains("Bad R_")
            || trimmed.contains("Kernel panic")
            || trimmed.contains("BUG:")
            || trimmed.contains("Bus error")
            || trimmed.contains("Floating point")
            || trimmed.contains("Illegal instruction")
            || trimmed.contains("SIGSEGV")
            || trimmed.contains("SIGFPE")
            || trimmed.contains("SIGBUS")
            || trimmed.contains("SIGKILL")
            || trimmed.contains("SIGILL")
            || trimmed.contains("SIGABRT");
        if is_diag {
            self.diag_line[..n].copy_from_slice(&b[..n]);
            self.diag_len = n;
        }
    }

    /// Enqueue a received byte into the 32-byte RX ring; false when full.
    pub fn push_rx(&mut self, byte: u8) -> bool {
        if self.rx_len >= self.rx.len() {
            return false;
        }
        self.rx[self.rx_len] = byte;
        self.rx_len += 1;
        true
    }

    /// True when the guest enabled the received-data-available interrupt (IER bit 0).
    pub fn rx_irq_enabled(&self) -> bool {
        self.ier & 0x01 != 0
    }

    /// Interrupt line state: received data (level) or THR empty (until IIR is read).
    pub fn irq_pending(&self) -> bool {
        (self.ier & 0x01 != 0 && self.rx_len > 0) || (self.ier & 0x02 != 0 && self.thre_pending)
    }

    /// True once the guest has transmitted a byte (it is up and running).
    pub fn tx_seen(&self) -> bool {
        self.tx_seen
    }

    /// Handle one port access; returns the value for reads (0 for writes).
    pub fn handle_io(&mut self, dom_id: u32, port: u16, is_write: bool, val: u32) -> u32 {
        let dlab = self.lcr & 0x80 != 0;
        let byte = val as u8;
        match port {
            0x3F8 if dlab => {
                if is_write {
                    self.dll = byte;
                    0
                } else {
                    self.dll as u32
                }
            }
            0x3F8 => {
                if is_write {
                    self.put(dom_id, byte);
                    self.thre_pending = self.ier & 0x02 != 0;
                    0
                } else if self.rx_len > 0 {
                    let b = self.rx[0];
                    self.rx.copy_within(1..self.rx_len, 0);
                    self.rx_len -= 1;
                    b as u32
                } else {
                    0
                }
            }
            0x3F9 if dlab => {
                if is_write {
                    self.dlm = byte;
                    0
                } else {
                    self.dlm as u32
                }
            }
            0x3F9 => {
                if is_write {
                    // Enabling the THR-empty interrupt raises it at once (THR is always empty).
                    self.thre_pending = byte & 0x02 != 0
                        && (self.ier & 0x02 != 0 && self.thre_pending || self.ier & 0x02 == 0);
                    self.ier = byte;
                    0
                } else {
                    self.ier as u32
                }
            }
            0x3FA => {
                if is_write {
                    self.fcr = byte;
                    0
                } else {
                    if self.ier & 0x01 != 0 && self.rx_len > 0 {
                        0x04 // received data available
                    } else if self.ier & 0x02 != 0 && self.thre_pending {
                        self.thre_pending = false; // reading IIR acknowledges THRE
                        0x02
                    } else {
                        0x01 // no interrupt pending
                    }
                }
            }
            0x3FB => {
                if is_write {
                    self.lcr = byte;
                    0
                } else {
                    self.lcr as u32
                }
            }
            0x3FC => {
                if is_write {
                    self.mcr = byte;
                    0
                } else {
                    self.mcr as u32
                }
            }
            0x3FD => {
                if is_write {
                    0
                } else {
                    0x60 | u32::from(self.rx_len > 0) // THRE | TEMT | DR
                }
            }
            0x3FE => {
                if is_write {
                    0
                } else {
                    0xB0 // DCD | DSR | CTS
                }
            }
            0x3FF => {
                if is_write {
                    self.scr = byte;
                    0
                } else {
                    self.scr as u32
                }
            }
            _ => 0,
        }
    }

    fn flush_line(&mut self, dom_id: u32) {
        if self.line_len == 0 {
            return;
        }
        self.capture_line();
        let s = core::str::from_utf8(&self.line[..self.line_len]).unwrap_or("");
        arch_x86_64::serial_println!("[linux-ttyS0] (d{}) {}", dom_id, s);
        self.line_len = 0;
    }

    fn put(&mut self, dom_id: u32, b: u8) {
        self.tx_seen = true;
        if crate::smp::online_cpus() > 1 {
            match b {
                b'\r' => {}
                b'\n' => {
                    self.capture_line();
                    let s = core::str::from_utf8(&self.line[..self.line_len]).unwrap_or("");
                    arch_x86_64::serial_println!("[linux-ttyS0] (d{}) {}", dom_id, s);
                    self.line_len = 0;
                }
                _ => {
                    if self.line_len >= self.line.len() {
                        self.flush_line(dom_id);
                    }
                    self.line[self.line_len] = b;
                    self.line_len += 1;
                }
            }
            return;
        }
        match b {
            b'\r' => {}
            b'\n' => {
                self.capture_line();
                self.line_len = 0;
                if !self.mid_line {
                    arch_x86_64::serial_print!("[linux-ttyS0] (d{}) ", dom_id);
                }
                arch_x86_64::serial_println!();
                self.mid_line = false;
            }
            _ => {
                if self.line_len < self.line.len() {
                    self.line[self.line_len] = b;
                    self.line_len += 1;
                }
                // Byte-immediate: the prefix opens each line, then bytes go out as they arrive.
                if !self.mid_line {
                    arch_x86_64::serial_print!("[linux-ttyS0] (d{}) ", dom_id);
                    self.mid_line = true;
                }
                arch_x86_64::serial_print!("{}", b as char);
            }
        }
    }

    /// Terminate a partially printed line (guest halted or died mid-line).
    pub fn flush(&mut self, dom_id: u32) {
        if crate::smp::online_cpus() > 1 {
            if self.line_len > 0 {
                self.flush_line(dom_id);
            }
        } else if self.line_len > 0 {
            self.capture_line();
            self.line_len = 0;
        }
        if self.mid_line {
            arch_x86_64::serial_println!();
            self.mid_line = false;
        }
    }
}
