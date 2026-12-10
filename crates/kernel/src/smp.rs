//! Symmetric Multi-Processing (SMP) AP bring-up via ACPI MADT and `INIT-SIPI-SIPI` (card 26.0).
//!
//! The BSP enumerates enabled Local APIC IDs from the ACPI MADT, allocates per-CPU kernel stacks
//! and `IA32_GS_BASE` state, installs a 16->32->64-bit trampoline at physical `0x8000` (inside the
//! reserved low 1 MiB) with a temporary 2 MiB identity mapping in `PML4[0]`, and wakes each AP
//! sequentially with `INIT` (10 ms) -> `SIPI` (200 us) -> `SIPI`. Under `-smp 1`, the trampoline
//! and IPI sequence are skipped completely so single-core boots are unaffected.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::arch::global_asm;
use core::mem::ManuallyDrop;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use arch_x86_64::acpi::{self, MAX_CPUS};
use arch_x86_64::cpu::{read_cr3, wrmsr};
use arch_x86_64::lapic;
use arch_x86_64::svm;

/// Interrupt-disabling spinlock (`cli` before lock, restore `RFLAGS.IF` after unlock).
pub struct IrqSpinLock<T> {
    inner: spin::Mutex<T>,
}

/// RAII guard for [`IrqSpinLock`] that releases the inner spinlock before restoring `RFLAGS.IF`.
pub struct IrqSpinGuard<'a, T> {
    guard: ManuallyDrop<spin::MutexGuard<'a, T>>,
    rflags: u64,
}

impl<T> IrqSpinLock<T> {
    pub const fn new(val: T) -> Self {
        Self {
            inner: spin::Mutex::new(val),
        }
    }

    pub fn lock(&self) -> IrqSpinGuard<'_, T> {
        let rflags: u64;
        // SAFETY: reading RFLAGS and clearing IF is permitted at CPL 0 and prevents
        // interrupt handlers on the same CPU from deadlocking on this lock.
        unsafe {
            core::arch::asm!(
                "pushfq",
                "pop {}",
                "cli",
                out(reg) rflags,
                options(nomem),
            );
        }
        let guard = ManuallyDrop::new(self.inner.lock());
        IrqSpinGuard { guard, rflags }
    }
}

impl<T> Deref for IrqSpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> DerefMut for IrqSpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> Drop for IrqSpinGuard<'_, T> {
    fn drop(&mut self) {
        // Release the spinlock BEFORE restoring interrupts.
        // SAFETY: `self.guard` is dropped exactly once here in `Drop`.
        unsafe {
            ManuallyDrop::drop(&mut self.guard);
        }
        if self.rflags & (1 << 9) != 0 {
            // SAFETY: interrupts were enabled when `lock()` was entered; restoring IF is safe.
            unsafe {
                core::arch::asm!("sti", options(nomem, nostack));
            }
        }
    }
}

const IA32_GS_BASE: u32 = 0xC000_0101;
const TRAMPOLINE_PHYS: u64 = 0x8000;
const TRAMPOLINE_VEC: u8 = (TRAMPOLINE_PHYS >> 12) as u8;
const TRAMPOLINE_ARGS_PHYS: u64 = 0x8F00;
const TMP_PDPT_PHYS: u64 = 0x9000;
const TMP_PD_PHYS: u64 = 0xA000;
const AP_STACK_BYTES: usize = 64 * 1024;

#[repr(C, align(64))]
pub struct PerCpu {
    /// Logical CPU index (`0` = BSP, `1..MAX_CPUS` = APs). Must stay at offset 0 for `gs:[0]`.
    pub cpu_id: u32,
    pub apic_id: AtomicU32,
    pub online: AtomicBool,
    pub svm_enabled: AtomicBool,
    pub hsave_pa: AtomicU64,
    pub next_asid: AtomicU32,
    pub asid_gen: AtomicU32,
    pub timer_depth: AtomicU32,
    pub fast_host_tick: AtomicBool,
    pub preempted: AtomicBool,
}

impl PerCpu {
    const fn empty(cpu_id: u32) -> Self {
        Self {
            cpu_id,
            apic_id: AtomicU32::new(0),
            online: AtomicBool::new(false),
            svm_enabled: AtomicBool::new(false),
            hsave_pa: AtomicU64::new(0),
            next_asid: AtomicU32::new(1),
            asid_gen: AtomicU32::new(1),
            timer_depth: AtomicU32::new(0),
            fast_host_tick: AtomicBool::new(false),
            preempted: AtomicBool::new(false),
        }
    }
}

static PER_CPU: [PerCpu; MAX_CPUS] = {
    let mut arr = [const { PerCpu::empty(0) }; MAX_CPUS];
    let mut i = 0;
    while i < MAX_CPUS {
        arr[i] = PerCpu::empty(i as u32);
        i += 1;
    }
    arr
};

static ONLINE_CPUS: AtomicU32 = AtomicU32::new(1);
static HHDM: AtomicU64 = AtomicU64::new(0);
static SVM_MAX_ASIDS: AtomicU32 = AtomicU32::new(2);
static SVM_FLUSH_BY_ASID: AtomicBool = AtomicBool::new(false);
static SMP_READY_QUEUE: IrqSpinLock<Vec<(Box<crate::domain::Domain>, Option<u32>)>> =
    IrqSpinLock::new(Vec::new());
static SMP_IN_FLIGHT: IrqSpinLock<Vec<u32>> = IrqSpinLock::new(Vec::new());
/// Queue of secondary guest vCPUs `(dom_ptr, ap_idx, hhdm)` dispatched to run concurrently on
/// physical host APs alongside their domain's BSP vCPU (card 31.2).
static SMP_VCPU_QUEUE: IrqSpinLock<Vec<(usize, usize, u64)>> = IrqSpinLock::new(Vec::new());

#[repr(C)]
struct TrampolineArgs {
    cr3: u64,
    stack_top: u64,
    entry: u64,
    cpu_id: u64,
}

global_asm!(
    r#"
    .section .rodata
    .global ap_trampoline_start
    .global ap_trampoline_end
    .align 16
ap_trampoline_start:
    .code16
    cli
    cld
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov bx, 0x8E18
    lgdt [bx]
    mov eax, cr0
    or eax, 1
    mov cr0, eax
    .byte 0x66, 0xEA
    .long 0x8000 + (ap_pm32 - ap_trampoline_start)
    .word 0x08

    .code32
ap_pm32:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov eax, cr4
    or eax, (1 << 5)
    mov cr4, eax
    mov eax, dword ptr [0x8F00]
    mov cr3, eax
    mov ecx, 0xC0000080
    rdmsr
    or eax, (1 << 8) | (1 << 11)
    wrmsr
    mov eax, cr0
    or eax, (1 << 31) | (1 << 16)
    mov cr0, eax
    mov eax, 0x8E58
    lgdt [eax]
    .byte 0xEA
    .long 0x8000 + (ap_lm64 - ap_trampoline_start)
    .word 0x08

    .code64
ap_lm64:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    xor ax, ax
    mov fs, ax
    mov gs, ax
    mov rsp, qword ptr [0x8F08]
    mov rdi, qword ptr [0x8F18]
    mov rax, qword ptr [0x8F10]
    jmp rax
ap_trampoline_end:
    .text
"#
);

unsafe extern "C" {
    static ap_trampoline_start: u8;
    static ap_trampoline_end: u8;
}

fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: RDTSC is unprivileged and side-effect free.
    unsafe {
        core::arch::asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack));
    }
    ((hi as u64) << 32) | (lo as u64)
}

fn delay_us(us: u64) {
    let khz = u64::from(crate::cpuid::tsc_khz()).max(100_000);
    let ticks = (us.saturating_mul(khz)) / 1000;
    let end = rdtsc().wrapping_add(ticks.max(1));
    while (rdtsc().wrapping_sub(end) as i64) < 0 {
        core::hint::spin_loop();
    }
}

/// Rust entry point jumped to by each AP after leaving the 64-bit trampoline.
extern "C" fn ap_entry_rust(cpu_id: u64) -> ! {
    let id = cpu_id as usize;
    let hhdm = HHDM.load(Ordering::Acquire);
    // SAFETY: each AP owns its exclusive `id` slot (`1..MAX_CPUS`) in `arch_x86_64::gdt`.
    unsafe {
        arch_x86_64::gdt::init_ap(id);
    }
    arch_x86_64::idt::init();
    lapic::enable_apic(hhdm);
    let apic_id = lapic::id(hhdm);
    PER_CPU[id]
        .apic_id
        .store(u32::from(apic_id), Ordering::Relaxed);
    let gs_ptr = &PER_CPU[id] as *const PerCpu as u64;
    // SAFETY: IA32_GS_BASE (0xC000_0101) exists on all x86-64 CPUs; `PER_CPU[id]` is `'static`.
    unsafe {
        wrmsr(IA32_GS_BASE, gs_ptr);
    }
    let host_xcr0 = crate::cpuid::host_xcr0();
    if host_xcr0 != 0 {
        // SAFETY: BSP verified XSAVE support and `host_xcr0` is a valid host XCR0 mask.
        unsafe {
            arch_x86_64::cpu::enable_xsave(host_xcr0);
        }
    }
    let hsave_pa = PER_CPU[id].hsave_pa.load(Ordering::Acquire);
    if hsave_pa != 0 && svm::enable_with_hsave(hsave_pa).is_ok() {
        PER_CPU[id].svm_enabled.store(true, Ordering::Release);
    }
    ONLINE_CPUS.fetch_add(1, Ordering::AcqRel);
    PER_CPU[id].online.store(true, Ordering::Release);
    ap_scheduler_loop(hhdm)
}

/// Idle/dispatch loop executed by every online AP after bring-up.
fn ap_scheduler_loop(hhdm: u64) -> ! {
    loop {
        // SAFETY: disable interrupts before checking the ready queue so a wakeup IPI
        // cannot be lost before `sti; hlt`.
        unsafe {
            core::arch::asm!("cli", options(nomem, nostack));
        }
        let ap_job = {
            let mut vq = SMP_VCPU_QUEUE.lock();
            if vq.is_empty() {
                None
            } else {
                Some(vq.remove(0))
            }
        };
        if let Some((dom_ptr, ap_idx, job_hhdm)) = ap_job {
            crate::sched::run_ap_vcpu_parallel(job_hhdm, dom_ptr, ap_idx);
            continue;
        }
        let next = {
            let mut q = SMP_READY_QUEUE.lock();
            if q.is_empty() {
                None
            } else {
                Some(q.remove(0))
            }
        };
        if let Some((mut dom, max_preempts)) = next {
            let id = dom.id;
            if !crate::sched::run_to_end(hhdm, &mut dom, max_preempts) {
                dom.state = hv_abi::DomState::Paused;
            }
            {
                let mut t = crate::domain::TABLE.lock();
                t.doms.push(*dom);
            }
            {
                let mut inflight = SMP_IN_FLIGHT.lock();
                if let Some(pos) = inflight.iter().position(|&x| x == id) {
                    inflight.remove(pos);
                }
            }
        } else {
            // SAFETY: `sti; hlt` atomically enables interrupts and halts until a wakeup IPI
            // arrives; `cli` re-masks before looping.
            unsafe {
                core::arch::asm!("sti; hlt; cli", options(nomem, nostack));
            }
        }
    }
}

/// Enumerate CPUs from the ACPI MADT and wake all APs via `INIT-SIPI-SIPI`.
pub fn init(hhdm: u64, rsdp_addr: Option<u64>) {
    HHDM.store(hhdm, Ordering::Release);
    lapic::enable_apic(hhdm);
    let bsp_apic = lapic::id(hhdm);
    PER_CPU[0]
        .apic_id
        .store(u32::from(bsp_apic), Ordering::Relaxed);
    let gs0 = &PER_CPU[0] as *const PerCpu as u64;
    // SAFETY: IA32_GS_BASE (0xC000_0101) exists on all x86-64 CPUs; `PER_CPU[0]` is `'static`.
    unsafe {
        wrmsr(IA32_GS_BASE, gs0);
    }
    PER_CPU[0].online.store(true, Ordering::Release);
    ONLINE_CPUS.store(1, Ordering::Release);

    let Some(rsdp) = rsdp_addr else {
        arch_x86_64::serial_println!("[smp] no RSDP; staying single-core (bsp apic={})", bsp_apic);
        return;
    };
    // SAFETY: `rsdp` is the Limine-provided RSDP address reachable through `hhdm`.
    let Some(topo) = (unsafe { acpi::parse_madt(rsdp, hhdm) }) else {
        arch_x86_64::serial_println!("[smp] no MADT; staying single-core (bsp apic={})", bsp_apic);
        return;
    };
    if topo.count <= 1 {
        arch_x86_64::serial_println!("[smp] 1 CPU online (bsp apic={})", bsp_apic);
        return;
    }

    // Install a temporary 2 MiB identity map (0..2 MiB) in PML4[0] using reserved low pages
    // 0x9000 (PDPT) and 0xA000 (PD) so APs can execute the trampoline after enabling CR0.PG.
    const P: u64 = 1;
    const RW: u64 = 1 << 1;
    const PS: u64 = 1 << 7;
    // SAFETY: reading host CR3 is side-effect free at CPL 0.
    let cr3 = unsafe { read_cr3() };
    let pml4_phys = cr3 & 0x000F_FFFF_FFFF_F000;
    let pml4_0_ptr = (hhdm + pml4_phys) as *mut u64;
    // SAFETY: `pml4_0_ptr` is entry 0 of the active PML4; `TMP_PDPT_PHYS`/`TMP_PD_PHYS` lie in
    // the reserved low 1 MiB (`memory::init` never allocates below 0x10_0000).
    let saved_pml4_0 = unsafe {
        let saved = core::ptr::read_volatile(pml4_0_ptr);
        core::ptr::write_bytes((hhdm + TMP_PDPT_PHYS) as *mut u8, 0, 4096);
        core::ptr::write_bytes((hhdm + TMP_PD_PHYS) as *mut u8, 0, 4096);
        core::ptr::write_volatile((hhdm + TMP_PD_PHYS) as *mut u64, P | RW | PS);
        core::ptr::write_volatile((hhdm + TMP_PDPT_PHYS) as *mut u64, TMP_PD_PHYS | P | RW);
        core::ptr::write_volatile(pml4_0_ptr, TMP_PDPT_PHYS | P | RW);
        core::arch::asm!("invlpg [{}]", in(reg) TRAMPOLINE_PHYS, options(nostack));
        saved
    };

    // Copy the 16->32->64-bit trampoline bytes to physical 0x8000, and stage the 32-bit
    // and 64-bit GDTs + descriptors at 0x8E00 / 0x8E40 inside the same page.
    let start = &raw const ap_trampoline_start as usize;
    let end = &raw const ap_trampoline_end as usize;
    let len = end - start;
    assert!(len <= 0xE00, "AP trampoline too large ({len} bytes)");
    // SAFETY: `start..end` is immutable `.rodata`; `hhdm + 0x8000..0x9000` is reserved low memory.
    unsafe {
        core::ptr::copy_nonoverlapping(
            start as *const u8,
            (hhdm + TRAMPOLINE_PHYS) as *mut u8,
            len,
        );
        let gdt32: [u64; 3] = [0, 0x00CF_9A00_0000_FFFF, 0x00CF_9200_0000_FFFF];
        core::ptr::copy_nonoverlapping(gdt32.as_ptr() as *const u8, (hhdm + 0x8E00) as *mut u8, 24);
        core::ptr::write_unaligned((hhdm + 0x8E18) as *mut u16, 23u16);
        core::ptr::write_unaligned((hhdm + 0x8E1A) as *mut u32, 0x8E00u32);

        let gdt64: [u64; 3] = [0, 0x00AF_9A00_0000_FFFF, 0x00CF_9200_0000_FFFF];
        core::ptr::copy_nonoverlapping(gdt64.as_ptr() as *const u8, (hhdm + 0x8E40) as *mut u8, 24);
        core::ptr::write_unaligned((hhdm + 0x8E58) as *mut u16, 23u16);
        core::ptr::write_unaligned((hhdm + 0x8E5A) as *mut u64, 0x8E40u64);
    }

    let svm_caps = svm::probe().ok();
    if let Some(caps) = svm_caps {
        SVM_MAX_ASIDS.store(caps.asids.max(2), Ordering::Release);
        SVM_FLUSH_BY_ASID.store(caps.flush_by_asid, Ordering::Release);
    }

    let mut next_cpu = 1usize;
    for &apic_id in &topo.apic_ids[..topo.count] {
        if apic_id == bsp_apic || next_cpu >= MAX_CPUS {
            continue;
        }
        if svm_caps.is_some() {
            if let Some(pa) = crate::memory::FRAMES
                .lock()
                .as_mut()
                .and_then(|f| f.alloc())
            {
                // SAFETY: `pa` is a freshly allocated 4 KiB frame reachable through `hhdm`.
                unsafe {
                    core::ptr::write_bytes((hhdm + pa) as *mut u8, 0, 4096);
                }
                PER_CPU[next_cpu].hsave_pa.store(pa, Ordering::Release);
            }
        }
        let stack = Box::leak(alloc::vec![0u8; AP_STACK_BYTES].into_boxed_slice());
        let stack_top = (stack.as_ptr() as u64 + AP_STACK_BYTES as u64) & !0xFu64;
        let args = TrampolineArgs {
            cr3: pml4_phys,
            stack_top,
            entry: ap_entry_rust as *const () as usize as u64,
            cpu_id: next_cpu as u64,
        };
        // SAFETY: `TRAMPOLINE_ARGS_PHYS` (0x8F00) is inside the reserved trampoline page and
        // APs are brought up one at a time.
        unsafe {
            core::ptr::write_volatile((hhdm + TRAMPOLINE_ARGS_PHYS) as *mut TrampolineArgs, args);
        }
        core::sync::atomic::fence(Ordering::SeqCst);

        // Standard INIT -> 10 ms -> SIPI -> 200 us -> SIPI sequence.
        lapic::send_init(hhdm, apic_id);
        delay_us(10_000);
        lapic::send_sipi(hhdm, apic_id, TRAMPOLINE_VEC);
        delay_us(200);
        if !PER_CPU[next_cpu].online.load(Ordering::Acquire) {
            lapic::send_sipi(hhdm, apic_id, TRAMPOLINE_VEC);
        }

        // Wait up to 200 ms for the AP to mark itself online.
        for _ in 0..200 {
            if PER_CPU[next_cpu].online.load(Ordering::Acquire) {
                break;
            }
            delay_us(1_000);
        }
        next_cpu += 1;
    }

    // Restore original PML4[0] now that all APs have entered higher-half kernel code.
    // SAFETY: `pml4_0_ptr` is entry 0 of the active PML4; no AP executes in low memory anymore.
    unsafe {
        core::ptr::write_volatile(pml4_0_ptr, saved_pml4_0);
        core::arch::asm!("invlpg [{}]", in(reg) TRAMPOLINE_PHYS, options(nostack));
    }

    let svm_cpus = PER_CPU
        .iter()
        .filter(|c| c.svm_enabled.load(Ordering::Acquire))
        .count();
    arch_x86_64::serial_println!(
        "[smp] {} of {} CPUs online (bsp apic={}, ap_svm={})",
        online_cpus(),
        topo.count,
        bsp_apic,
        svm_cpus
    );
}

/// Record BSP's SVM host-save region and ASID capabilities once `hv::phase2` enables SVM.
pub fn register_bsp_svm(hsave_pa: u64, max_asids: u32, flush_by_asid: bool) {
    PER_CPU[0].hsave_pa.store(hsave_pa, Ordering::Release);
    PER_CPU[0].svm_enabled.store(true, Ordering::Release);
    SVM_MAX_ASIDS.store(max_asids.max(2), Ordering::Release);
    SVM_FLUSH_BY_ASID.store(flush_by_asid, Ordering::Release);
}

/// Return the [`PerCpu`] record for the calling CPU via `gs:[0]`.
pub fn current_cpu() -> &'static PerCpu {
    let id: u32;
    // SAFETY: `IA32_GS_BASE` points to `&PER_CPU[cpu_id]` on BSP and every AP,
    // with `cpu_id: u32` at offset 0.
    unsafe {
        core::arch::asm!("mov {:e}, gs:[0]", out(reg) id, options(nostack, readonly, preserves_flags));
    }
    let idx = id as usize;
    if idx < MAX_CPUS {
        &PER_CPU[idx]
    } else {
        &PER_CPU[0]
    }
}

/// Allocate/refresh a per-CPU ASID and TLB control word for `d` before `VMRUN`,
/// and record the executing host CPU's APIC ID in `d.last_apic_id`.
pub fn prepare_asid(d: &mut crate::domain::Domain) -> (u32, u32) {
    let cpu = current_cpu();
    let max_asids = SVM_MAX_ASIDS.load(Ordering::Relaxed).max(2);
    let flush_by_asid = SVM_FLUSH_BY_ASID.load(Ordering::Relaxed);
    let cur_gen = cpu.asid_gen.load(Ordering::Relaxed);
    let tlb_ctl = if d.last_cpu == cpu.cpu_id && d.last_asid != 0 && d.last_asid_gen == cur_gen {
        if flush_by_asid { 3 } else { 1 }
    } else {
        let mut asid = cpu.next_asid.fetch_add(1, Ordering::Relaxed);
        let (asid_val, gen_val, ctl) = if asid >= max_asids {
            cpu.next_asid.store(2, Ordering::Relaxed);
            let new_gen = cpu.asid_gen.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            asid = 1;
            (asid, new_gen, 1)
        } else {
            (asid, cur_gen, if flush_by_asid { 3 } else { 1 })
        };
        d.last_cpu = cpu.cpu_id;
        d.last_asid = asid_val;
        d.last_asid_gen = gen_val;
        ctl
    };
    d.last_apic_id = cpu.apic_id.load(Ordering::Relaxed);
    (d.last_asid, tlb_ctl)
}

/// Allocate/refresh a per-CPU ASID and TLB control word for a secondary vCPU (`ApVcpu`).
pub fn prepare_ap_asid(ap: &mut crate::domain::ApVcpu) -> (u32, u32) {
    let cpu = current_cpu();
    let max_asids = SVM_MAX_ASIDS.load(Ordering::Relaxed).max(2);
    let flush_by_asid = SVM_FLUSH_BY_ASID.load(Ordering::Relaxed);
    let cur_gen = cpu.asid_gen.load(Ordering::Relaxed);
    let tlb_ctl = if ap.last_cpu == cpu.cpu_id && ap.last_asid != 0 && ap.last_asid_gen == cur_gen {
        if flush_by_asid { 3 } else { 1 }
    } else {
        let mut asid = cpu.next_asid.fetch_add(1, Ordering::Relaxed);
        let (asid_val, gen_val, ctl) = if asid >= max_asids {
            cpu.next_asid.store(2, Ordering::Relaxed);
            let new_gen = cpu.asid_gen.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            asid = 1;
            (asid, new_gen, 1)
        } else {
            (asid, cur_gen, if flush_by_asid { 3 } else { 1 })
        };
        ap.last_cpu = cpu.cpu_id;
        ap.last_asid = asid_val;
        ap.last_asid_gen = gen_val;
        ctl
    };
    let apic = cpu.apic_id.load(Ordering::Relaxed);
    ap.last_apic_id = apic;
    ap.host_apic_id.store(apic, Ordering::Relaxed);
    (ap.last_asid, tlb_ctl)
}

/// True when another online SVM-capable host AP is available beyond the calling CPU.
pub fn has_spare_ap() -> bool {
    let cur = current_cpu().cpu_id;
    PER_CPU[1..].iter().any(|c| {
        c.cpu_id != cur && c.online.load(Ordering::Acquire) && c.svm_enabled.load(Ordering::Acquire)
    })
}

/// Enqueue a secondary guest vCPU to execute concurrently on an idle host AP.
pub fn submit_ap_vcpu(hhdm: u64, dom_ptr: usize, ap_idx: usize) {
    SMP_VCPU_QUEUE.lock().push((dom_ptr, ap_idx, hhdm));
    let cur = current_cpu().cpu_id;
    for cpu in &PER_CPU[1..] {
        if cpu.cpu_id != cur
            && cpu.online.load(Ordering::Acquire)
            && cpu.svm_enabled.load(Ordering::Acquire)
        {
            let apic = cpu.apic_id.load(Ordering::Relaxed) as u8;
            lapic::send_ipi(hhdm, apic, lapic::WAKEUP_VECTOR);
        }
    }
}

/// Send a host wakeup IPI to `apic_id` (interrupting a guest `VMRUN` via `EXIT_INTR`).
pub fn kick_host_apic(hhdm: u64, apic_id: u32) {
    if apic_id < 256 {
        lapic::send_ipi(hhdm, apic_id as u8, lapic::WAKEUP_VECTOR);
    }
}

/// Submit a ready domain for concurrent execution on an idle AP (or synchronously on BSP
/// when running single-core `-smp 1`). `max_preempts = None` runs to completion; `Some(n)` runs
/// one preemption-budgeted slice (like `DomUnpause`).
pub fn submit_domain(hhdm: u64, mut dom: crate::domain::Domain, max_preempts: Option<u32>) {
    let ap_svm_ready = PER_CPU[1..]
        .iter()
        .any(|c| c.online.load(Ordering::Acquire) && c.svm_enabled.load(Ordering::Acquire));
    if !ap_svm_ready {
        if !crate::sched::run_to_end(hhdm, &mut dom, max_preempts) {
            dom.state = hv_abi::DomState::Paused;
        }
        crate::domain::TABLE.lock().doms.push(dom);
        return;
    }
    let id = dom.id;
    SMP_IN_FLIGHT.lock().push(id);
    SMP_READY_QUEUE.lock().push((Box::new(dom), max_preempts));
    for cpu in &PER_CPU[1..] {
        if cpu.online.load(Ordering::Acquire) && cpu.svm_enabled.load(Ordering::Acquire) {
            let apic = cpu.apic_id.load(Ordering::Relaxed) as u8;
            lapic::send_ipi(hhdm, apic, lapic::WAKEUP_VECTOR);
        }
    }
}

/// True if `dom_id` is currently queued or executing on an AP.
pub fn is_in_flight(dom_id: u32) -> bool {
    SMP_IN_FLIGHT.lock().contains(&dom_id)
}

/// Number of CPUs currently online (BSP + brought-up APs).
pub fn online_cpus() -> u32 {
    ONLINE_CPUS.load(Ordering::Acquire)
}

/// Fill `out` with the APIC IDs of all online CPUs and return the count.
pub fn online_apic_ids(out: &mut [u32; MAX_CPUS]) -> usize {
    let mut n = 0usize;
    for cpu in &PER_CPU {
        if cpu.online.load(Ordering::Acquire) {
            out[n] = cpu.apic_id.load(Ordering::Relaxed);
            n += 1;
        }
    }
    n
}
