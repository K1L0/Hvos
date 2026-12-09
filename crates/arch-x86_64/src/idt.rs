//! Interrupt Descriptor Table and its exception handlers.
//!
//! The breakpoint handler returns (it is used as a self-test in `main`). The
//! fatal handlers (`#UD`, `#GP`, `#PF`, `#DF`) print a diagnostic and exit
//! QEMU with code `0x11`; they never call `panic!`, so "KERNEL PANIC" is not
//! printed for them.
//!
//! The `#PF` handler is only installed when the `selftest-df` feature is OFF:
//! card 1.5 needs it absent so that a page fault on an unmapped address
//! escalates to a double fault (`#DF`) on the IST stack.

use core::arch::asm;
use spin::lazy::Lazy;
#[cfg(not(feature = "selftest-df"))]
use x86_64::structures::idt::PageFaultErrorCode;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame};

use crate::cpu::qemu_exit;
use crate::gdt;

/// Read the current value of CR2 (the linear address that caused a page fault).
///
/// Only used by the `#PF` handler, which is excluded under `selftest-df`.
#[cfg(not(feature = "selftest-df"))]
fn cr2() -> u64 {
    let value: u64;
    unsafe {
        // SAFETY: `mov reg, cr2` only reads a control register into an output
        // register; it has no other side effects and clobbers nothing.
        asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

/// `#BP` (int3): print and return. Used as a self-test in `main`.
extern "x86-interrupt" fn breakpoint(_frame: InterruptStackFrame) {
    crate::serial_println!("[exc] #BP");
}

/// `#UD` (ud2): print the frame, then exit QEMU.
extern "x86-interrupt" fn invalid_opcode(frame: InterruptStackFrame) {
    crate::serial_println!("[exc] #UD {:?}", frame);
    qemu_exit(0x11)
}

/// `#GP`: print the error code and frame, then exit QEMU.
extern "x86-interrupt" fn general_protection_fault(frame: InterruptStackFrame, code: u64) {
    crate::serial_println!("[exc] #GP code={:#x} {:?}", code, frame);
    qemu_exit(0x11)
}

/// `#PF`: print CR2, the error code, and the frame, then exit QEMU.
///
/// Only installed when `selftest-df` is OFF (card 1.5 needs it absent).
#[cfg(not(feature = "selftest-df"))]
extern "x86-interrupt" fn page_fault(frame: InterruptStackFrame, code: PageFaultErrorCode) {
    crate::serial_println!("[exc] #PF addr={:#x} code={:?} {:?}", cr2(), code, frame);
    qemu_exit(0x11)
}

/// `#DF`: print, report whether we are on the IST stack, then exit QEMU.
extern "x86-interrupt" fn double_fault(frame: InterruptStackFrame, code: u64) -> ! {
    crate::serial_println!("[exc] #DF code={:#x} {:?}", code, frame);
    let rsp: u64;
    unsafe {
        // SAFETY: `mov reg, rsp` only reads the stack pointer into an output
        // register; it has no other side effects and clobbers nothing.
        asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags));
    }
    if gdt::on_df_stack(rsp) {
        crate::serial_println!("[exc] #DF on IST stack");
    } else {
        crate::serial_println!("[exc] #DF NOT on IST stack");
    }
    qemu_exit(0x11)
}

extern "x86-interrupt" fn lapic_timer(_frame: InterruptStackFrame) {
    crate::lapic::on_tick();
}

extern "x86-interrupt" fn lapic_wakeup(_frame: InterruptStackFrame) {
    crate::lapic::on_wakeup();
}

extern "x86-interrupt" fn lapic_spurious(_frame: InterruptStackFrame) {}

static IDT: Lazy<InterruptDescriptorTable> = Lazy::new(|| {
    let mut idt = InterruptDescriptorTable::new();
    idt.breakpoint.set_handler_fn(breakpoint);
    idt.invalid_opcode.set_handler_fn(invalid_opcode);
    idt.general_protection_fault
        .set_handler_fn(general_protection_fault);
    #[cfg(not(feature = "selftest-df"))]
    idt.page_fault.set_handler_fn(page_fault);
    idt[crate::lapic::TIMER_VECTOR].set_handler_fn(lapic_timer);
    idt[crate::lapic::WAKEUP_VECTOR].set_handler_fn(lapic_wakeup);
    idt[crate::lapic::SPURIOUS_VECTOR].set_handler_fn(lapic_spurious);
    let df_options = idt.double_fault.set_handler_fn(double_fault);
    unsafe {
        // SAFETY: `DOUBLE_FAULT_IST_INDEX` is 0, a valid IST index (0..7), and
        // is not shared with any other interrupt. The TSS (see `gdt`) provides
        // the IST stack the CPU will switch to before invoking the handler.
        df_options.set_stack_index(gdt::DOUBLE_FAULT_IST_INDEX);
    }
    idt
});

/// Load the IDT.
pub fn init() {
    IDT.load();
}
