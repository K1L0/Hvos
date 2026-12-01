//! Raw serial echo self-test (feature `selftest-echo`).

use arch_x86_64::serial::try_read_byte;
use arch_x86_64::serial_println;

const MAX_LINE: usize = 127;

/// Echo each non-empty input line as "[echo] <line>"; exit QEMU after "q".
pub fn run() -> ! {
    let mut buf = [0u8; MAX_LINE];
    let mut len = 0usize;
    loop {
        let Some(b) = try_read_byte() else {
            core::hint::spin_loop();
            continue;
        };
        if b != b'\r' && b != b'\n' {
            if len < MAX_LINE {
                buf[len] = b;
                len += 1;
            }
            continue;
        }
        if len == 0 {
            continue;
        }
        let line = core::str::from_utf8(&buf[..len]).unwrap_or("?");
        serial_println!("[echo] {}", line);
        if line == "q" {
            arch_x86_64::cpu::qemu_exit(0x10);
        }
        len = 0;
    }
}
