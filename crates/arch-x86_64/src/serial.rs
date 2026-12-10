//! 16550 UART serial output on COM1 (0x3F8), no external crate.

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::cpu::{inb, outb};

static SERIAL_LOCK: AtomicBool = AtomicBool::new(false);
static COM1_PRESENT: AtomicBool = AtomicBool::new(true);

/// Bounded spin limit waiting for 16550 THRE (prevents infinite hangs when COM1 is absent).
const TX_SPIN_LIMIT: u32 = 10_000;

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

/// Returns `true` if a legacy 16550 COM1 UART was detected at `0x3F8`.
pub fn is_present() -> bool {
    COM1_PRESENT.load(Ordering::Relaxed)
}

/// Initialize COM1 for 115200 baud, 8N1.
///
/// On physical motherboards without a legacy SuperIO COM1 UART, port `0x3FD` (LSR) floats at
/// `0xFF`. Detecting that up front marks COM1 absent so subsequent serial prints and reads
/// return immediately instead of spinning forever.
pub fn init() {
    let base = COM1;
    // SAFETY: Reading COM1 LSR (`0x3FD`) is a side-effect-free ISA port probe.
    let lsr_pre = unsafe { inb(base + 5) };
    if lsr_pre == 0xFF {
        COM1_PRESENT.store(false, Ordering::Relaxed);
        return;
    }
    // SAFETY: Standard 16550 UART initialization on COM1 I/O ports `0x3F8..=0x3FF`.
    unsafe {
        outb(base + 1, 0x00); // Disable interrupts
        outb(base + 3, 0x80); // Enable DLAB (divisor latch access bit)
        outb(base + 0, 0x03); // Divisor low byte (1)
        outb(base + 1, 0x00); // Divisor high byte (0)
        outb(base + 3, 0x03); // 8 bits, no parity, one stop bit
        outb(base + 2, 0x01); // Enable FIFO without clearing it (keeps early input)
        outb(base + 4, 0x0B); // IRQs enabled, RTS/DSR set
    }
    // SAFETY: Re-reading LSR confirms a UART responded rather than a floating bus.
    let lsr_post = unsafe { inb(base + 5) };
    COM1_PRESENT.store(lsr_post != 0xFF, Ordering::Relaxed);
}

/// Read one byte from COM1 if the receiver has data ready.
pub fn try_read_byte() -> Option<u8> {
    if !is_present() {
        return None;
    }
    // SAFETY: port I/O on the COM1 line status and receive registers has no
    // memory-safety side effects.
    unsafe {
        let lsr = inb(COM1 + 5);
        if lsr != 0xFF && (lsr & 1) != 0 {
            Some(inb(COM1))
        } else {
            None
        }
    }
}

/// Write a single byte to COM1 with a bounded non-blocking LSR check.
fn write_byte(b: u8) {
    if !is_present() {
        return;
    }
    // SAFETY: Port I/O on COM1 LSR (`0x3FD`) and THR (`0x3F8`); bounded spin ensures
    // writes never hang if the UART stops responding or LSR floats to `0xFF`.
    unsafe {
        for _ in 0..TX_SPIN_LIMIT {
            let lsr = inb(COM1 + 5);
            if lsr == 0xFF {
                COM1_PRESENT.store(false, Ordering::Relaxed);
                return;
            }
            if lsr & 0x20 != 0 {
                outb(COM1, b);
                return;
            }
            core::hint::spin_loop();
        }
    }
}

/// A writer for COM1. Unit struct: no state, a fresh value per call.
pub struct Serial;

impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if !is_present() {
            return Ok(());
        }
        for b in s.bytes() {
            if b == b'\n' {
                write_byte(b'\r');
            }
            write_byte(b);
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
