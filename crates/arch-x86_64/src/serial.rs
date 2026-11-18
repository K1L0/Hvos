//! 16550 UART serial output on COM1 (0x3F8), no external crate.

use core::fmt;

use crate::cpu::{inb, outb};

/// COM1 base I/O port.
const COM1: u16 = 0x3F8;

/// Initialize COM1 for 115200 baud, 8N1.
pub fn init() {
    let base = COM1;
    unsafe {
        outb(base + 1, 0x00); // Disable interrupts
        outb(base + 3, 0x80); // Enable DLAB (divisor latch access bit)
        outb(base + 0, 0x03); // Divisor low byte (1)
        outb(base + 1, 0x00); // Divisor high byte (0)
        outb(base + 3, 0x03); // 8 bits, no parity, one stop bit
        outb(base + 2, 0xC7); // Enable FIFO, clear it, 14-byte threshold
        outb(base + 4, 0x0B); // IRQs enabled, RTS/DSR set
    }
}

/// A writer for COM1. Unit struct: no state, a fresh value per call.
pub struct Serial;

impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                unsafe {
                    outb(COM1, b'\r');
                }
            }
            unsafe {
                // Spin until the transmitter holding register is empty (THRE).
                while inb(COM1 + 5) & 0x20 == 0 {}
                outb(COM1, b);
            }
        }
        Ok(())
    }
}

/// Print to the serial port.
#[macro_export]
macro_rules! serial_print {
    ($($arg:tt)*) => {
        {
            use core::fmt::Write;
            let mut s = $crate::serial::Serial;
            let _ = s.write_fmt(format_args!($($arg)*));
        }
    };
}

/// Print a line to the serial port.
#[macro_export]
macro_rules! serial_println {
    () => ($crate::serial_print!("\n"));
    ($fmt:expr) => ($crate::serial_print!(concat!($fmt, "\n")));
    ($fmt:expr, $($arg:tt)*) => ($crate::serial_print!(concat!($fmt, "\n"), $($arg)*));
}
