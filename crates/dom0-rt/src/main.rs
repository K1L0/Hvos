//! dom0 runtime: the privileged control-plane guest (card 5.3). Loaded at GPA 0x1_0000.
#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use hv_abi::{ABI_VERSION, HV_VERSION, Hc, ImageKind, SysInfo, split_version};

#[cfg(feature = "shell")]
mod compositor;
#[cfg(feature = "shell")]
mod dhcp_client;
#[cfg(feature = "shell")]
mod pkg_repo;
#[cfg(feature = "shell")]
mod shell;
#[cfg(feature = "shell")]
mod sys_firewall;
#[cfg(feature = "shell")]
mod sys_net;
#[cfg(feature = "shell")]
mod sys_usb;
#[cfg(feature = "shell")]
mod sys_vpn;
#[cfg(feature = "shell")]
mod tabs;
#[cfg(feature = "shell")]
#[path = "../../virtio-modern/src/topbar.rs"]
#[allow(dead_code)]
pub mod topbar;

/// Staging buffers inside dom0's 32 MiB of RAM (see docs/DOM0.md).
/// All staging GPAs sit at `>= 0x01A0_0000` (clear of the ELF image, enforced by `linker.ld`
/// and `xtask/src/iso.rs`) and well below the stack top (`0x01FF_0000`).
const SYSINFO_GPA: u64 = 0x01E2_0000;
const DOMCREATE_GPA: u64 = 0x01E2_1000;
const DOMBUILD_GPA: u64 = 0x01E2_1100;
/// Where a flat child image is loaded inside the child.
const CHILD_LOAD_GPA: u64 = 0x1000;

global_asm!(
    r#"
    .section .text._start, "ax"
    .global _start
_start:
    mov rsp, 0x1FF0000
    xor ebp, ebp
    call dom0_main
2:
    hlt
    jmp 2b

    # Flat child image: three ticks via ConsoleWrite, each followed by SchedYield.
    .section .rodata.hello, "a"
    .balign 16
    .global hello_start
    .global hello_end
hello_start:
    lea rdi, [rip + 20f]
    mov esi, 13
    mov eax, 1
    vmmcall
    mov eax, 3
    vmmcall
    lea rdi, [rip + 21f]
    mov esi, 13
    mov eax, 1
    vmmcall
    mov eax, 3
    vmmcall
    lea rdi, [rip + 22f]
    mov esi, 13
    mov eax, 1
    vmmcall
    mov eax, 3
    vmmcall
3:
    hlt
    jmp 3b
20: .ascii "hello tick 0\n"
21: .ascii "hello tick 1\n"
22: .ascii "hello tick 2\n"
hello_end:
"#
);

unsafe extern "C" {
    static hello_start: u8;
    static hello_end: u8;
}

/// Last failed hypercall metadata recorded by `hc`/`hc3`/`hc4`/`hc6` for verbose diagnostics.
#[cfg(feature = "shell")]
pub(crate) static mut LAST_HC_OP: u64 = 0;
#[cfg(feature = "shell")]
pub(crate) static mut LAST_HC_DOM: u64 = 0;

/// Issue a hypercall (VMMCALL at CPL 0). Returns the raw RAX.
fn hc(n: Hc, a0: u64, a1: u64) -> i64 {
    let mut rax = n as u64;
    // SAFETY: VMMCALL is the hypervisor ABI (docs/ABI.md); it only changes RAX and
    // reads guest memory the caller passes by GPA.
    unsafe {
        asm!("vmmcall", inout("rax") rax, in("rdi") a0, in("rsi") a1,
             in("rdx") 0u64, in("r10") 0u64, in("r8") 0u64, options(nostack));
    }
    let r = rax as i64;
    #[cfg(feature = "shell")]
    if r < 0 {
        // SAFETY: dom0 is single-threaded; records the most recent failing hypercall metadata.
        unsafe {
            LAST_HC_OP = n as u64;
            LAST_HC_DOM = match n {
                Hc::DomUnpause
                | Hc::DomPause
                | Hc::DomDestroy
                | Hc::DomConsoleInput
                | Hc::DomGpuMode
                | Hc::NetAttach => a0,
                Hc::DomSmpRun => a1,
                _ => 0,
            };
        }
    }
    r
}

fn puts(s: &[u8]) {
    hc(Hc::ConsoleWrite, s.as_ptr() as u64, s.len() as u64);
}

fn shutdown() -> ! {
    hc(Hc::Shutdown, 0, 0);
    loop {
        // SAFETY: halting the vCPU has no memory effects.
        unsafe { asm!("hlt") };
    }
}

fn check(op: Hc, dom: u64, r: i64) {
    if r < 0 {
        let mut line = Line::new();
        line.str(b"[dom0] op=")
            .str(op.name().as_bytes())
            .str(b"(")
            .num(op as u64)
            .str(b") dom=")
            .num(dom)
            .str(b" err=-")
            .num(r.unsigned_abs())
            .str(b"(")
            .str(hv_abi::Errno::reason_i64(r).as_bytes())
            .str(b")\n")
            .print();
        shutdown();
    }
}

/// Small fixed-capacity line buffer for console output.
struct Line {
    buf: [u8; 96],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Line {
            buf: [0; 96],
            len: 0,
        }
    }

    fn str(&mut self, s: &[u8]) -> &mut Self {
        for b in s {
            if self.len < self.buf.len() {
                self.buf[self.len] = *b;
                self.len += 1;
            }
        }
        self
    }

    fn num(&mut self, mut v: u64) -> &mut Self {
        let mut tmp = [0u8; 20];
        let mut n = 0;
        loop {
            tmp[n] = b'0' + (v % 10) as u8;
            n += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while n > 0 {
            n -= 1;
            self.str(&tmp[n..n + 1]);
        }
        self
    }

    fn print(&self) {
        puts(&self.buf[..self.len]);
    }
}

fn sysinfo() -> SysInfo {
    let r = hc(Hc::SysInfo, SYSINFO_GPA, 0);
    check(Hc::SysInfo, 0, r);
    // SAFETY: SYSINFO_GPA is identity-mapped RAM inside dom0, the hypervisor just filled it
    // with a repr(C) SysInfo, and nothing else aliases it.
    unsafe { core::ptr::read_volatile(SYSINFO_GPA as *const SysInfo) }
}

#[cfg_attr(feature = "shell", allow(unreachable_code))]
#[unsafe(no_mangle)]
extern "C" fn dom0_main() -> ! {
    let v = hc(Hc::Version, 0, 0);
    if v < 0 || split_version(v as u64) != (ABI_VERSION, HV_VERSION) {
        puts(b"[dom0] version mismatch\n");
        shutdown();
    }
    puts(b"[dom0] online abi=1 hv=1\n");

    #[cfg(feature = "shell")]
    shell::run();

    let before = sysinfo();
    Line::new()
        .str(b"[dom0] sysinfo cpus=")
        .num(before.nr_cpus as u64)
        .str(b" free=")
        .num(before.pool_free_pages)
        .str(b"\n")
        .print();

    // DomCreate: 256 pages, one vCPU, name "hello".
    let mut name = [0u8; 16];
    name[..5].copy_from_slice(b"hello");
    let create = hv_abi::DomCreate {
        abi: ABI_VERSION,
        flags: 0,
        mem_pages: 256,
        nr_vcpus: 1,
        _pad: 0,
        name,
    };
    // SAFETY: DOMCREATE_GPA is identity-mapped dom0 RAM reserved for this request.
    unsafe { core::ptr::write_volatile(DOMCREATE_GPA as *mut hv_abi::DomCreate, create) };
    let id = hc(Hc::DomCreate, DOMCREATE_GPA, 0);
    check(Hc::DomCreate, 0, id);

    let src = &raw const hello_start as u64;
    let len = &raw const hello_end as u64 - src;
    let build = hv_abi::DomBuild {
        domid: id as u32,
        kind: ImageKind::Flat as u32,
        src_gpa: src,
        src_len: len,
        load_gpa: CHILD_LOAD_GPA,
    };
    // SAFETY: DOMBUILD_GPA is identity-mapped dom0 RAM reserved for this request.
    unsafe { core::ptr::write_volatile(DOMBUILD_GPA as *mut hv_abi::DomBuild, build) };
    check(Hc::DomBuild, id as u64, hc(Hc::DomBuild, DOMBUILD_GPA, 0));
    Line::new()
        .str(b"[dom0] spawned dom")
        .num(id as u64)
        .str(b"\n")
        .print();

    // Runs the child until it halts.
    check(Hc::DomUnpause, id as u64, hc(Hc::DomUnpause, id as u64, 0));
    check(Hc::DomDestroy, id as u64, hc(Hc::DomDestroy, id as u64, 0));

    let after = sysinfo();
    if after.pool_free_pages != before.pool_free_pages {
        puts(b"[dom0] frames LEAKED\n");
        shutdown();
    }
    Line::new()
        .str(b"[dom0] destroyed dom")
        .num(id as u64)
        .str(b"\n")
        .print();
    shutdown()
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    shutdown()
}
