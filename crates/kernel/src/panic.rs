//! Kernel panic handler: render GOP panic banner (if framebuffer present), report over serial,
//! dump the flight recorder, then exit QEMU / halt bare metal cleanly.

use arch_x86_64::cpu::qemu_exit;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Render on the Limine GOP framebuffer first so bare-metal hosts without a serial cable
    // always display the panic message on the physical monitor.
    let fb_res = crate::fb::panic_render(info);
    arch_x86_64::serial_print!("\n=== KERNEL PANIC ===\n{}\n", info);
    if let Some((w, h, px)) = fb_res {
        arch_x86_64::serial_println!(
            "[panic-fb] rendered GOP banner {}x{} painted={}px",
            w,
            h,
            px
        );
    }
    // Dump flight recorder trace (card 36.0).
    crate::trace::panic_dump();
    qemu_exit(0x11);
}
