//! 16550 UART serial output on COM1 (0x3F8), no external crate.

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::cpu::{inb, outb};

static SERIAL_LOCK: AtomicBool = AtomicBool::new(false);

/// Acquire the serial output spinlock, execute `f`, and release it.
pub fn with_lock<R>(f: impl FnOnce(&mut Serial) -> R) -> R {
    while SERIAL_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    let mut s = Serial;
    let r = f(&mut s);
    SERIAL_LOCK.store(false, Ordering::Release);
    r
}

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
        outb(base + 2, 0x01); // Enable FIFO without clearing it (keeps early input)
        outb(base + 4, 0x0B); // IRQs enabled, RTS/DSR set
    }
}

/// Read one byte from COM1 if the receiver has data ready.
pub fn try_read_byte() -> Option<u8> {
    // SAFETY: port I/O on the COM1 line status and receive registers has no
    // memory-safety side effects.
    unsafe {
        if inb(COM1 + 5) & 1 != 0 {
            Some(inb(COM1))
        } else {
            None
        }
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
            $crate::serial::with_lock(|s| {
                let _ = s.write_fmt(format_args!($($arg)*));
            });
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
