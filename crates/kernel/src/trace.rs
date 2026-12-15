//! Lock-free per-CPU flight recorder (card 36.0).
//!
//! Fixed-size ring buffers (`MAX_CPUS = 16`, `RING_LEN = 2048`) using `AtomicU64`
//! head cursors. No heap allocation, `no_std` compatible.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU64, Ordering};

use hv_abi::{
    TRACE_FAULT, TRACE_GPU_BLIT, TRACE_HYPERCALL, TRACE_IRQ_INJECT, TRACE_PKG, TRACE_SNAPSHOT,
    TRACE_SND_PUMP, TRACE_TEMPLATE, TRACE_VIRTIO_SND_TX, TRACE_VMEXIT, TraceEvent,
};

/// Maximum number of CPUs supported by the flight recorder.
pub const MAX_CPUS: usize = 16;
/// Ring buffer length per CPU (must be a power of 2 for fast modulo).
pub const RING_LEN: usize = 2048;
/// Ring mask for fast modulo (RING_LEN - 1).
const RING_MASK: usize = RING_LEN - 1;
/// Number of entries to dump per CPU on panic.
const PANIC_DUMP_ENTRIES: usize = 64;

/// Per-CPU ring buffer state.
struct CpuRing {
    /// Ring buffer of trace events.
    buffer: UnsafeCell<[TraceEvent; RING_LEN]>,
    /// Monotonically increasing head cursor (index of next write).
    head: AtomicU64,
    /// Total events recorded (including wrapped).
    total_recorded: AtomicU64,
    /// Total events dropped due to buffer full (should be 0 with lock-free design).
    total_dropped: AtomicU64,
    /// Per-kind event totals since the last clear (kind 0..15) for hot-path profiling.
    kinds: [AtomicU64; 16],
}

// SAFETY: each CPU writes only to its own CpuRing slot.
unsafe impl Sync for CpuRing {}

impl CpuRing {
    const fn new() -> Self {
        Self {
            buffer: UnsafeCell::new(
                [TraceEvent {
                    tsc: 0,
                    dom_id: 0,
                    vcpu_id: 0,
                    cpu_id: 0,
                    kind: 0,
                    flags: 0,
                    arg0: 0,
                    arg1: 0,
                }; RING_LEN],
            ),
            head: AtomicU64::new(0),
            total_recorded: AtomicU64::new(0),
            total_dropped: AtomicU64::new(0),
            kinds: [const { AtomicU64::new(0) }; 16],
        }
    }
}

/// Global array of per-CPU ring buffers.
static CPU_RINGS: [CpuRing; MAX_CPUS] = [const { CpuRing::new() }; MAX_CPUS];

/// Get the current CPU index (0..MAX_CPUS-1).
/// Falls back to 0 if the CPU ID is out of range.
#[inline]
fn current_cpu_idx() -> usize {
    let cpu = crate::smp::current_cpu();
    (cpu.cpu_id as usize).min(MAX_CPUS - 1)
}

/// Record a trace event to the current CPU's ring buffer.
///
/// This is lock-free and never blocks. Uses a single atomic fetch_add on the head cursor.
/// If the buffer wraps, older entries are overwritten (flight recorder semantics).
pub fn record(dom_id: u16, vcpu_id: u8, kind: u16, flags: u16, arg0: u32, arg1: u32) {
    let cpu_idx = current_cpu_idx();
    let ring = &CPU_RINGS[cpu_idx];

    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    let tsc = unsafe { core::arch::x86_64::_rdtsc() };

    let head = ring.head.fetch_add(1, Ordering::Relaxed);
    let idx = (head as usize) & RING_MASK;

    unsafe {
        (*ring.buffer.get())[idx] = TraceEvent {
            tsc,
            dom_id,
            vcpu_id,
            cpu_id: cpu_idx as u8,
            kind,
            flags,
            arg0,
            arg1,
        };
    }

    ring.total_recorded.fetch_add(1, Ordering::Relaxed);
    if let Some(slot) = ring.kinds.get(kind as usize) {
        slot.fetch_add(1, Ordering::Relaxed);
    }
}

/// Record a VMEXIT event.
#[inline]
pub fn record_vmexit(dom_id: u16, vcpu_id: u8, exit_code: u64, info1: u64, info2: u64) {
    record(
        dom_id,
        vcpu_id,
        TRACE_VMEXIT,
        exit_code as u16,
        info1 as u32,
        info2 as u32,
    );
}

/// Record a hypercall event.
#[inline]
pub fn record_hypercall(dom_id: u16, vcpu_id: u8, hc_num: u64, arg0: u64, arg1: u64) {
    record(
        dom_id,
        vcpu_id,
        TRACE_HYPERCALL,
        hc_num as u16,
        arg0 as u32,
        arg1 as u32,
    );
}

/// Record a virtio-snd TX event.
#[inline]
pub fn record_virtio_snd_tx(dom_id: u16, vcpu_id: u8, bytes: u32, frames: u32) {
    record(dom_id, vcpu_id, TRACE_VIRTIO_SND_TX, 0, bytes, frames);
}

/// Record an SND_PUMP cycle event.
#[inline]
pub fn record_snd_pump(dom_id: u16, vcpu_id: u8, focused_dom: u32, bytes_submitted: u64) {
    record(
        dom_id,
        vcpu_id,
        TRACE_SND_PUMP,
        focused_dom as u16,
        bytes_submitted as u32,
        (bytes_submitted >> 32) as u32,
    );
}

/// Record a GPU blit flush event.
#[inline]
pub fn record_gpu_blit(dom_id: u16, vcpu_id: u8, pixels: u32, force_full: u16) {
    record(dom_id, vcpu_id, TRACE_GPU_BLIT, force_full, pixels, 0);
}

/// Record an IRQ injection event.
#[inline]
pub fn record_irq_inject(dom_id: u16, vcpu_id: u8, vector: u8, target_vcpu: u8) {
    record(
        dom_id,
        vcpu_id,
        TRACE_IRQ_INJECT,
        vector as u16,
        target_vcpu as u32,
        0,
    );
}

/// Record a fault event (#PF, #GP, etc.).
#[inline]
pub fn record_fault(dom_id: u16, vcpu_id: u8, vector: u8, error_code: u64, rip: u64) {
    record(
        dom_id,
        vcpu_id,
        TRACE_FAULT,
        vector as u16,
        error_code as u32,
        rip as u32,
    );
}

/// Record a VM snapshot operation (`TRACE_SNAPSHOT`, card 38.0): op in `flags`, target `dom_id`
/// in `arg0`, result in `arg1`.
#[inline]
pub fn record_snapshot(dom_id: u16, vcpu_id: u8, op: u16, target_dom: u32, result: u32) {
    record(dom_id, vcpu_id, TRACE_SNAPSHOT, op, target_dom, result);
}

/// Record an `hvpkg` registry operation (`TRACE_PKG`, card 39.0): `PkgOp` in `flags`, owner
/// `dom_id` in `arg0`, encoded result in `arg1`.
#[inline]
pub fn record_pkg(dom_id: u16, vcpu_id: u8, op: u16, owner_dom: u32, result: u32) {
    record(dom_id, vcpu_id, TRACE_PKG, op, owner_dom, result);
}

/// Record a TemplateVM / CoW overlay operation (`TRACE_TEMPLATE`, card 41.0): `TemplateOp` in
/// `flags`, target `dom_id` in `arg0`, encoded result in `arg1`.
#[inline]
pub fn record_template(dom_id: u16, vcpu_id: u8, op: u16, target_dom: u32, result: u32) {
    record(dom_id, vcpu_id, TRACE_TEMPLATE, op, target_dom, result);
}

/// Dump the last `count` entries from all active CPU ring buffers to the serial console.
pub fn dump_all(count: usize) -> usize {
    let mut cpus_dumped = 0;
    for (cpu_idx, ring) in CPU_RINGS.iter().enumerate() {
        let total = ring.total_recorded.load(Ordering::Relaxed);
        if total == 0 {
            continue;
        }
        cpus_dumped += 1;
        let head = ring.head.load(Ordering::Relaxed);
        let start = if total > count as u64 {
            head.wrapping_sub(count as u64)
        } else {
            0
        };
        let entries = total.min(count as u64) as usize;

        arch_x86_64::serial_println!(
            "[trace] CPU {}: {} entries (head={}, total={}, dropped={})",
            cpu_idx,
            entries,
            head,
            total,
            ring.total_dropped.load(Ordering::Relaxed)
        );
        let mut kinds = alloc::string::String::new();
        for (k, slot) in ring.kinds.iter().enumerate() {
            let n = slot.load(Ordering::Relaxed);
            if n > 0 {
                use core::fmt::Write;
                let _ = write!(kinds, " k{}={}", k, n);
            }
        }
        if !kinds.is_empty() {
            arch_x86_64::serial_println!("[trace]   kinds:{}", kinds);
        }

        for i in 0..entries {
            let idx = ((start + i as u64) & RING_MASK as u64) as usize;
            let ev = &unsafe { (*ring.buffer.get())[idx] };
            arch_x86_64::serial_println!(
                "[trace]   [{}] tsc={:#x} dom={} vcpu={} kind={} flags={:#x} arg0={:#x} arg1={:#x}",
                i,
                ev.tsc,
                ev.dom_id,
                ev.vcpu_id,
                ev.kind,
                ev.flags,
                ev.arg0,
                ev.arg1
            );
        }
    }
    cpus_dumped
}

/// Clear all CPU ring buffers.
pub fn clear_all() {
    for ring in CPU_RINGS.iter() {
        ring.head.store(0, Ordering::Relaxed);
        ring.total_recorded.store(0, Ordering::Relaxed);
        ring.total_dropped.store(0, Ordering::Relaxed);
        for slot in ring.kinds.iter() {
            slot.store(0, Ordering::Relaxed);
        }
        // Buffer content is left as-is (will be overwritten on next record).
    }
}

/// Get per-CPU statistics.
pub fn stats() -> [(usize, u64, u64, u64); MAX_CPUS] {
    let mut out = [(0, 0, 0, 0); MAX_CPUS];
    for (i, ring) in CPU_RINGS.iter().enumerate() {
        out[i] = (
            i,
            ring.head.load(Ordering::Relaxed),
            ring.total_recorded.load(Ordering::Relaxed),
            ring.total_dropped.load(Ordering::Relaxed),
        );
    }
    out
}

/// Panic handler hook: dump last PANIC_DUMP_ENTRIES per CPU.
pub fn panic_dump() {
    arch_x86_64::serial_println!(
        "[trace] === PANIC DUMP (last {} per CPU) ===",
        PANIC_DUMP_ENTRIES
    );
    dump_all(PANIC_DUMP_ENTRIES);
    arch_x86_64::serial_println!("[trace] === END PANIC DUMP ===");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_event_size() {
        assert_eq!(core::mem::size_of::<TraceEvent>(), 24);
        assert_eq!(core::mem::align_of::<TraceEvent>(), 8);
    }

    #[test]
    fn ring_len_power_of_two() {
        assert_eq!(RING_LEN & (RING_LEN - 1), 0);
    }

    #[test]
    fn record_and_dump() {
        // Clear first
        clear_all();

        // Record a few events on CPU 0
        record(1, 0, TRACE_VMEXIT, 0x100, 0x200, 0x300);
        record(1, 0, TRACE_HYPERCALL, 0x400, 0x500, 0x600);

        let cpu0_stats = stats()[0];
        assert_eq!(cpu0_stats.2, 2); // total_recorded

        // Dump
        let dumped = dump_all(10);
        assert_eq!(dumped, 1);

        // Clear again
        clear_all();
        let cpu0_stats = stats()[0];
        assert_eq!(cpu0_stats.2, 0);
    }
}
