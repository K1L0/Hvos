//! x86_64 CPU primitives: I/O port access and QEMU control.

use core::arch::asm;

/// Write a byte to an I/O port.
pub unsafe fn outb(port: u16, v: u8) {
    unsafe {
        asm!(
            "out dx, al",
            in("dx") port,
            in("al") v,
            options(nomem, nostack, preserves_flags)
        );
    }
}

/// Read a byte from an I/O port.
pub unsafe fn inb(port: u16) -> u8 {
    let ret: u8;
    unsafe {
        asm!(
            "in al, dx",
            in("dx") port,
            out("al") ret,
            options(nomem, nostack, preserves_flags)
        );
    }
    ret
}

/// Exit QEMU with the given status code.
///
/// QEMU reports the exit status as `(code << 1) | 1`.
pub fn qemu_exit(code: u8) -> ! {
    unsafe {
        outb(0xf4, code);
    }
    loop {
        unsafe {
            asm!("hlt", options(nomem, nostack));
        }
    }
}

/// Halt the CPU in an infinite loop.
pub fn halt_loop() -> ! {
    loop {
        unsafe {
            asm!("hlt", options(nomem, nostack));
        }
    }
}
