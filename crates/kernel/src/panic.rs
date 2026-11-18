//! Kernel panic handler: report over serial, then exit QEMU with a failure code.

use arch_x86_64::cpu::qemu_exit;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    arch_x86_64::serial_print!("\n=== KERNEL PANIC ===\n{}\n", info);
    qemu_exit(0x11);
}
