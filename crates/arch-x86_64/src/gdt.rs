//! Global Descriptor Table, Task State Segment (with a double-fault IST
//! stack), and the segment selectors they produce.
//!
//! The double-fault handler (see `idt`) is installed with the IST index
//! `DOUBLE_FAULT_IST_INDEX`, so when a double fault occurs the CPU switches
//! to `DF_STACK` before invoking the handler. `on_df_stack` lets the handler
//! report whether it actually ran on that IST stack.

use spin::lazy::Lazy;
use x86_64::VirtAddr;
use x86_64::instructions::segmentation::{CS, DS, ES, SS, Segment};
use x86_64::instructions::tables::load_tss;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;

/// IST slot used for the double-fault handler.
pub const DOUBLE_FAULT_IST_INDEX: u16 = 0;

/// Size of the dedicated double-fault stack (5 pages).
const STACK_SIZE: usize = 4096 * 5;

/// A 16-byte-aligned stack buffer.
///
/// The byte array is the stack the CPU writes to when delivering a double
/// fault; Rust never reads it, hence `allow(dead_code)`.
#[repr(align(16))]
#[allow(dead_code)]
struct Stack([u8; STACK_SIZE]);

/// Dedicated stack the CPU switches to when delivering a double fault.
static mut DF_STACK: Stack = Stack([0; STACK_SIZE]);

/// The TSS, with the double-fault IST entry pointing at the top of `DF_STACK`.
static TSS: Lazy<TaskStateSegment> = Lazy::new(|| {
    let mut tss = TaskStateSegment::new();
    tss.interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] =
        VirtAddr::from_ptr(&raw const DF_STACK) + STACK_SIZE as u64; // top of stack
    tss
});

/// The GDT plus the selectors we need to load.
struct Selectors {
    code: SegmentSelector,
    data: SegmentSelector,
    tss: SegmentSelector,
}

static GDT: Lazy<(GlobalDescriptorTable, Selectors)> = Lazy::new(|| {
    let mut gdt = GlobalDescriptorTable::new();
    let code = gdt.append(Descriptor::kernel_code_segment());
    let data = gdt.append(Descriptor::kernel_data_segment());
    let tss = gdt.append(Descriptor::tss_segment(&TSS));
    (gdt, Selectors { code, data, tss })
});

/// Load the GDT, the segment registers, and the TSS.
pub fn init() {
    let (gdt, selectors) = &*GDT;
    gdt.load();
    unsafe {
        // SAFETY: `selectors.code`/`selectors.data` are valid kernel segment
        // selectors from the GDT we just loaded, and `selectors.tss` points at
        // the TSS descriptor we appended. Loading them is the documented way
        // to activate the GDT/TSS.
        CS::set_reg(selectors.code);
        SS::set_reg(selectors.data);
        DS::set_reg(selectors.data);
        ES::set_reg(selectors.data);
        load_tss(selectors.tss);
    }
}

/// Return true if `rsp` lies inside `DF_STACK`'s address range.
///
/// Used by the double-fault handler to prove the IST stack was used.
pub fn on_df_stack(rsp: u64) -> bool {
    let base = &raw const DF_STACK as u64;
    rsp >= base && rsp < base + STACK_SIZE as u64
}
