//! A 512-byte BIOS boot sector that prints a message to COM1 and then
//! exits QEMU via the isa-debug-exit device (port 0xF4).
//!
//! Layout (loaded at 0x7C00):
//!   bytes  0..27  = CODE (27 bytes)
//!   bytes 27..43  = MSG  ("HVOS-SELFTEST-OK\0", 16 bytes)
//!   bytes 43..510 = zero padding
//!   bytes 510..512= 0x55 0xAA (boot signature)

/// Real-mode code. `CODE.len()` must be 27 (0x1B) so that the message
/// lands at 0x7C00 + 0x1B = 0x7C1B, which is what `mov si,0x7C1B` targets.
pub const CODE: &[u8] = &[
    0x31, 0xC0, // xor ax, ax
    0x8E, 0xD8, // mov ds, ax
    0xBA, 0xF8, 0x03, // mov dx, 0x3F8 (COM1)
    0xBE, 0x1B, 0x7C, // mov si, 0x7C1B (start of MSG)
    0xAC, // lodsb
    0x84, 0xC0, // test al, al
    0x74, 0x03, // jz done
    0xEE, // out dx, al
    0xEB, 0xF8, // jmp back to lodsb
    // done:
    0xBA, 0xF4, 0x00, // mov dx, 0xF4 (isa-debug-exit)
    0xB0, 0x10, // mov al, 0x10
    0xEE, // out dx, al (exit QEMU)
    0xF4, // hlt
    0xEB, 0xFE, // jmp $ (halt loop)
];

/// Message printed to COM1, NUL-terminated.
pub const MSG: &[u8] = b"HVOS-SELFTEST-OK\0";

/// Build the full 512-byte boot sector: CODE, then MSG, then zero padding,
/// with the 0x55 0xAA signature at bytes 510..512.
pub fn boot_sector() -> [u8; 512] {
    let mut sector = [0u8; 512];
    sector[..CODE.len()].copy_from_slice(CODE);
    let msg_start = CODE.len();
    sector[msg_start..msg_start + MSG.len()].copy_from_slice(MSG);
    sector[510] = 0x55;
    sector[511] = 0xAA;
    sector
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_is_512() {
        assert_eq!(boot_sector().len(), 512);
    }

    #[test]
    fn boot_signature() {
        let s = boot_sector();
        assert_eq!(&s[510..512], &[0x55, 0xAA]);
    }

    #[test]
    fn message_present() {
        let s = boot_sector();
        let found = s.windows(MSG.len()).any(|w| w == MSG);
        assert!(found, "MSG not found in boot sector");
    }

    #[test]
    fn code_length_is_27() {
        assert_eq!(CODE.len(), 27);
    }
}
