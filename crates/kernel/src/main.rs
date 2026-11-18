#![no_std]
#![no_main]

mod boot;
mod panic;

use arch_x86_64::cpu::qemu_exit;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    arch_x86_64::serial::init();
    arch_x86_64::serial_println!("[hvos] serial online");
    assert!(
        boot::BASE_REVISION.is_supported(),
        "Limine base revision not supported"
    );
    qemu_exit(0x10);
}
