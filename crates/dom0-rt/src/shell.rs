//! Interactive `dom0>` shell (card 6.2): an `hvsh::Backend` built only on hv-abi hypercalls.
use core::arch::{asm, global_asm};
use core::fmt::{self, Write};

use hv_abi::GrantMapReq;
use hv_abi::{ABI_VERSION, DomBuild, DomCreate, DomInfo, DomState, Hc, ImageKind, SysInfo};
use hvsh::{Backend, CmdError, CmdSpec, Feed, LineEditor, Outcome};

use super::{CHILD_LOAD_GPA, DOMBUILD_GPA, DOMCREATE_GPA, SYSINFO_GPA, hc, hello_end, hello_start};

/// Staging buffers in dom0 RAM, after the ones used by main.rs (see docs/DOM0.md).
const DOMLIST_GPA: u64 = 0x0019_2000;
const READ_GPA: u64 = 0x0019_3000;
const MAX_DOMS: usize = 8;
const CHILD_PAGES: u64 = 256;
/// Largest ConsoleWrite/ConsoleRead chunk the hypervisor accepts.
const CHUNK: usize = 128;
/// Request struct for `Hc::GrantMap`, in dom0 RAM after the other staging buffers.
const GRANTREQ_GPA: u64 = 0x0019_4000;
/// Where dom0 maps a domU's grant page (outside dom0's own 2 MiB RAM).
const FOREIGN_GPA: u64 = 0x0020_0000;
/// Largest echo reply dom0 reads back.
const REPLY_MAX: usize = 256;

global_asm!(
    r#"
    .section .rodata.payloads, "a"
    .balign 16
    .global npf_start
    .global npf_end
npf_start:
    mov eax, dword ptr [0x10000000]
1:
    hlt
    jmp 1b
npf_end:

    .balign 16
    .global spin_start
    .global spin_end
spin_start:
2:
    jmp 2b
spin_end:

    .balign 16
    .global echo_start
    .global echo_end
echo_start:
    mov rsp, 0xF0000
    mov ebx, 0x80000
    # init request ring (0x80000) and response ring (0x80800): magic, cap, head, tail
    mov dword ptr [rbx], 0x48564348
    mov dword ptr [rbx + 4], 1984
    mov dword ptr [rbx + 8], 0
    mov dword ptr [rbx + 12], 0
    mov dword ptr [rbx + 0x800], 0x48564348
    mov dword ptr [rbx + 0x804], 1984
    mov dword ptr [rbx + 0x808], 0
    mov dword ptr [rbx + 0x80c], 0
    # GrantOffer(gpa = 0x80000, flags = WRITE)
    mov eax, 22
    mov edi, 0x80000
    mov esi, 1
    vmmcall
    # "[echo-svc] grant_ref=<n>\n" at 0x81000
    lea rsi, [rip + 30f]
    mov edi, 0x81000
    mov ecx, 21
    cld
    rep movsb
    mov r8, rax
    xor ecx, ecx
4:
    xor edx, edx
    mov rax, r8
    mov r9d, 10
    div r9
    mov r8, rax
    add edx, 48
    push rdx
    inc ecx
    test r8, r8
    jnz 4b
5:
    pop rdx
    mov byte ptr [rdi], dl
    inc rdi
    dec ecx
    jnz 5b
    mov byte ptr [rdi], 10
    inc rdi
    mov esi, edi
    sub esi, 0x81000
    mov edi, 0x81000
    mov eax, 1
    vmmcall
    mov eax, 3
    vmmcall
6:
    # request ring: r12 = head, r13 = tail
    mov r12d, dword ptr [rbx + 8]
    mov r13d, dword ptr [rbx + 12]
    cmp r12d, r13d
    je 9f
    cmp r12d, 1984
    jae 8f
    cmp r13d, 1984
    jae 8f
    lea r14, [rbx + 64]
    mov r15d, r12d
    call 20f
    movzx r8d, al
    call 20f
    shl eax, 8
    or r8d, eax
    cmp r8d, 1000
    ja 8f
    xor r9d, r9d
7:
    cmp r9d, r8d
    jae 10f
    call 20f
    mov byte ptr [r9 + 0x81006], al
    inc r9d
    jmp 7b
8:
    # corrupt/oversized request: drop everything queued
    mov dword ptr [rbx + 8], r13d
    jmp 9f
10:
    mov dword ptr [rbx + 8], r15d
    mov dword ptr [0x81000], 0x6f686365
    mov word ptr [0x81004], 0x203a
    # response ring at r11 = 0x80800: free = 1983 - ((tail + 1984 - head) % 1984)
    lea r11, [rbx + 0x800]
    mov edx, dword ptr [r11 + 8]
    mov r15d, dword ptr [r11 + 12]
    cmp edx, 1984
    jae 9f
    cmp r15d, 1984
    jae 9f
    mov eax, r15d
    add eax, 1984
    sub eax, edx
    cmp eax, 1984
    jb 11f
    sub eax, 1984
11:
    mov ecx, 1983
    sub ecx, eax
    lea r10d, [r8 + 6]
    lea eax, [r10 + 2]
    cmp eax, ecx
    ja 9f
    lea r14, [r11 + 64]
    mov eax, r10d
    call 21f
    mov eax, r10d
    shr eax, 8
    call 21f
    xor r9d, r9d
12:
    cmp r9d, r10d
    jae 13f
    movzx eax, byte ptr [r9 + 0x81000]
    call 21f
    inc r9d
    jmp 12b
13:
    mov dword ptr [r11 + 12], r15d
9:
    mov eax, 3
    vmmcall
    jmp 6b
20:
    # read one ring byte: al = [r14 + r15], r15 = (r15 + 1) % 1984
    movzx eax, byte ptr [r14 + r15]
    inc r15d
    cmp r15d, 1984
    jb 22f
    xor r15d, r15d
22:
    ret
21:
    # write one ring byte: [r14 + r15] = al, r15 = (r15 + 1) % 1984
    mov byte ptr [r14 + r15], al
    inc r15d
    cmp r15d, 1984
    jb 23f
    xor r15d, r15d
23:
    ret
30: .ascii "[echo-svc] grant_ref="
echo_end:

    .balign 16
    .global irq_start
    .global irq_end
irq_start:
    mov rsp, 0xF0000
    cld
    # zero IDT/GDT/scratch page 0x84000..0x85000 and the wake flag
    mov edi, 0x84000
    mov ecx, 512
    xor eax, eax
    rep stosq
    mov byte ptr [0x82000], 0
    # GDT at 0x84800: null, code64 (0x08), data (0x10); GDTR at 0x84f00
    movabs rax, 0x00AF9A000000FFFF
    mov qword ptr [0x84808], rax
    movabs rax, 0x00CF92000000FFFF
    mov qword ptr [0x84810], rax
    mov word ptr [0x84f00], 23
    mov qword ptr [0x84f02], 0x84800
    lgdt [0x84f00]
    # IDT at 0x84000; interrupt gate for vector 0x40 at +0x400; IDTR at 0x84f10
    lea rax, [rip + 40f]
    mov word ptr [0x84400], ax
    mov word ptr [0x84402], 0x08
    mov byte ptr [0x84405], 0x8e
    shr rax, 16
    mov word ptr [0x84406], ax
    shr rax, 16
    mov dword ptr [0x84408], eax
    mov word ptr [0x84f10], 0x40f
    mov qword ptr [0x84f12], 0x84000
    lidt [0x84f10]
    # request ring (0x80000) and response ring (0x80800): magic, cap, head, tail
    mov ebx, 0x80000
    mov dword ptr [rbx], 0x48564348
    mov dword ptr [rbx + 4], 1984
    mov dword ptr [rbx + 8], 0
    mov dword ptr [rbx + 12], 0
    mov dword ptr [rbx + 0x800], 0x48564348
    mov dword ptr [rbx + 0x804], 1984
    mov dword ptr [rbx + 0x808], 0
    mov dword ptr [rbx + 0x80c], 0
    # GrantOffer(gpa = 0x80000, flags = WRITE)
    mov eax, 22
    mov edi, 0x80000
    mov esi, 1
    vmmcall
    # EventBind(peer_domid = 1, vector = 0x40) request at 0x84f20
    mov dword ptr [0x84f20], 1
    mov dword ptr [0x84f24], 0x40
    mov eax, 27
    mov edi, 0x84f20
    xor esi, esi
    vmmcall
1:
    sti
    hlt
    cmp byte ptr [0x82000], 0
    je 1b
    mov byte ptr [0x82000], 0
    # request ring: r12 = head, r13 = tail
    mov r12d, dword ptr [rbx + 8]
    mov r13d, dword ptr [rbx + 12]
    cmp r12d, r13d
    je 1b
    cmp r12d, 1984
    jae 8f
    cmp r13d, 1984
    jae 8f
    lea r14, [rbx + 64]
    mov r15d, r12d
    call 20f
    movzx r8d, al
    call 20f
    shl eax, 8
    or r8d, eax
    cmp r8d, 1000
    ja 8f
    xor r9d, r9d
7:
    cmp r9d, r8d
    jae 10f
    call 20f
    mov byte ptr [r9 + 0x8100a], al
    inc r9d
    jmp 7b
8:
    # corrupt/oversized request: drop everything queued
    mov dword ptr [rbx + 8], r13d
    jmp 1b
10:
    mov dword ptr [rbx + 8], r15d
    # reply = "irq-echo: " + message at 0x81000
    mov dword ptr [0x81000], 0x2d717269
    mov dword ptr [0x81004], 0x6f686365
    mov word ptr [0x81008], 0x203a
    # response ring at r11 = 0x80800: free = 1983 - ((tail + 1984 - head) % 1984)
    lea r11, [rbx + 0x800]
    mov edx, dword ptr [r11 + 8]
    mov r15d, dword ptr [r11 + 12]
    cmp edx, 1984
    jae 1b
    cmp r15d, 1984
    jae 1b
    mov eax, r15d
    add eax, 1984
    sub eax, edx
    cmp eax, 1984
    jb 11f
    sub eax, 1984
11:
    mov ecx, 1983
    sub ecx, eax
    lea r10d, [r8 + 10]
    lea eax, [r10 + 2]
    cmp eax, ecx
    ja 1b
    lea r14, [r11 + 64]
    mov eax, r10d
    call 21f
    mov eax, r10d
    shr eax, 8
    call 21f
    xor r9d, r9d
12:
    cmp r9d, r10d
    jae 13f
    movzx eax, byte ptr [r9 + 0x81000]
    call 21f
    inc r9d
    jmp 12b
13:
    mov dword ptr [r11 + 12], r15d
    jmp 1b
20:
    # read one ring byte: al = [r14 + r15], r15 = (r15 + 1) % 1984
    movzx eax, byte ptr [r14 + r15]
    inc r15d
    cmp r15d, 1984
    jb 22f
    xor r15d, r15d
22:
    ret
21:
    # write one ring byte: [r14 + r15] = al, r15 = (r15 + 1) % 1984
    mov byte ptr [r14 + r15], al
    inc r15d
    cmp r15d, 1984
    jb 23f
    xor r15d, r15d
23:
    ret
40:
    # ISR for vector 0x40: flag the main loop, return
    mov byte ptr [0x82000], 1
    iretq
irq_end:

    .balign 16
    .global virtio_start
    .global virtio_end
virtio_start:
    cld
    # zero result page 0x80000, queue pages 0x90000/0xA0000 (8 KiB each), I/O buffers 0xB0000
    xor eax, eax
    mov edi, 0x80000
    mov ecx, 512
    rep stosq
    mov edi, 0x90000
    mov ecx, 1024
    rep stosq
    mov edi, 0xA0000
    mov ecx, 1024
    rep stosq
    mov edi, 0xB0000
    mov ecx, 512
    rep stosq
    # GrantOffer(gpa = 0x80000, flags = WRITE): result page for dom0
    mov eax, 22
    mov edi, 0x80000
    mov esi, 1
    vmmcall
    # probe 00:01.0 (virtio-console 1af4:1003) via 0xCF8/0xCFC; BAR0 -> r12
    mov dx, 0xCF8
    mov eax, 0x80000800
    out dx, eax
    mov dx, 0xCFC
    in eax, dx
    cmp eax, 0x10031AF4
    jne 90f
    mov dx, 0xCF8
    mov eax, 0x80000810
    out dx, eax
    mov dx, 0xCFC
    in eax, dx
    and eax, 0xFFFFFFFC
    mov r12d, eax
    # probe 00:02.0 (virtio-blk 1af4:1001); BAR0 -> r13
    mov dx, 0xCF8
    mov eax, 0x80001000
    out dx, eax
    mov dx, 0xCFC
    in eax, dx
    cmp eax, 0x10011AF4
    jne 90f
    mov dx, 0xCF8
    mov eax, 0x80001010
    out dx, eax
    mov dx, 0xCFC
    in eax, dx
    and eax, 0xFFFFFFFC
    mov r13d, eax
    # ---- virtio-blk: ACK, DRIVER, queue 0 at pfn 0x90, DRIVER_OK ----
    lea rdx, [r13 + 0x12]
    mov al, 1
    out dx, al
    mov al, 3
    out dx, al
    lea rdx, [r13 + 0x0E]
    xor eax, eax
    out dx, ax
    lea rdx, [r13 + 0x08]
    mov eax, 0x90
    out dx, eax
    lea rdx, [r13 + 0x12]
    mov al, 7
    out dx, al
    # descriptors: hdr(16, NEXT) -> data(512, NEXT) -> status(1, WRITE)
    mov qword ptr [0x90000], 0xB0000
    mov dword ptr [0x90008], 16
    mov word ptr [0x9000C], 1
    mov word ptr [0x9000E], 1
    mov qword ptr [0x90010], 0xB0100
    mov dword ptr [0x90018], 512
    mov word ptr [0x9001C], 1
    mov word ptr [0x9001E], 2
    mov qword ptr [0x90020], 0xB0300
    mov dword ptr [0x90028], 1
    mov word ptr [0x9002C], 2
    mov word ptr [0x9002E], 0
    # write request: type OUT (1), sector 0, data = "hvos-virtio-blk\0"
    mov dword ptr [0xB0000], 1
    mov byte ptr [0xB0300], 0xFF
    lea rsi, [rip + 92f]
    mov edi, 0xB0100
    mov ecx, 16
    rep movsb
    mov word ptr [0x90402], 1
    lea rdx, [r13 + 0x10]
    xor eax, eax
    out dx, ax
    cmp byte ptr [0xB0300], 0
    jne 90f
    # read request: type IN (0), data buffer device-writable, cleared first
    mov dword ptr [0xB0000], 0
    mov byte ptr [0xB0300], 0xFF
    mov word ptr [0x9001C], 3
    xor eax, eax
    mov edi, 0xB0100
    mov ecx, 64
    rep stosq
    mov word ptr [0x90406], 0
    mov word ptr [0x90402], 2
    lea rdx, [r13 + 0x10]
    xor eax, eax
    out dx, ax
    cmp byte ptr [0xB0300], 0
    jne 90f
    mov esi, 0xB0100
    lea rdi, [rip + 92f]
    mov ecx, 16
    repe cmpsb
    jne 90f
    mov esi, 0xB0100
    mov edi, 0x80010
    mov ecx, 16
    rep movsb
    mov dword ptr [0x80004], 1
    # ---- virtio-console: queue 1 (TX) at pfn 0xA0 ----
    lea rdx, [r12 + 0x12]
    mov al, 1
    out dx, al
    mov al, 3
    out dx, al
    lea rdx, [r12 + 0x0E]
    mov eax, 1
    out dx, ax
    lea rdx, [r12 + 0x08]
    mov eax, 0xA0
    out dx, eax
    lea rdx, [r12 + 0x12]
    mov al, 7
    out dx, al
    mov qword ptr [0xA0000], 0xB0400
    mov dword ptr [0xA0008], 17
    lea rsi, [rip + 93f]
    mov edi, 0xB0400
    mov ecx, 17
    rep movsb
    mov word ptr [0xA0402], 1
    lea rdx, [r12 + 0x10]
    mov eax, 1
    out dx, ax
    cmp word ptr [0xA1002], 1
    jne 90f
    mov esi, 0xB0400
    mov edi, 0x80040
    mov ecx, 17
    rep movsb
    mov dword ptr [0x80008], 1
90:
    # "DONE" magic last, then IF=0; hlt (the hypervisor treats that as finished)
    mov dword ptr [0x80000], 0x454E4F44
91:
    cli
    hlt
    jmp 91b
92: .ascii "hvos-virtio-blk\0"
93: .ascii "hello-from-virtio"
virtio_end:
"#
);

unsafe extern "C" {
    static npf_start: u8;
    static npf_end: u8;
    static spin_start: u8;
    static spin_end: u8;
    static echo_start: u8;
    static echo_end: u8;
    static irq_start: u8;
    static irq_end: u8;
    static virtio_start: u8;
    static virtio_end: u8;
}

/// Line-buffered console writer over `Hc::ConsoleWrite`.
///
/// The hypervisor prefixes every ConsoleWrite with "[hc] (dN) ", so output is collected and
/// sent as whole lines; `flush` pushes out a partial line (prompt, echo).
pub struct Console {
    buf: [u8; CHUNK],
    len: usize,
}

impl Console {
    pub const fn new() -> Self {
        Console {
            buf: [0; CHUNK],
            len: 0,
        }
    }

    pub fn flush(&mut self) {
        if self.len > 0 {
            // The buffer lives in identity-mapped dom0 RAM, so its address is its GPA.
            hc(Hc::ConsoleWrite, self.buf.as_ptr() as u64, self.len as u64);
            self.len = 0;
        }
    }
}

impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            self.buf[self.len] = b;
            self.len += 1;
            if b == b'\n' || self.len == CHUNK {
                self.flush();
            }
        }
        Ok(())
    }
}

const COMMANDS: &[CmdSpec] = &[
    CmdSpec {
        name: "sys-info",
        usage: "sys-info",
        help: "show hypervisor ABI, CPU and memory summary",
    },
    CmdSpec {
        name: "mem",
        usage: "mem",
        help: "print free and total frames",
    },
    CmdSpec {
        name: "vm-create",
        usage: "vm-create <hello|npf|spin|echo-svc|irq-echo> [name]",
        help: "create a domain",
    },
    CmdSpec {
        name: "chan-ping",
        usage: "chan-ping <id> <text>",
        help: "send text to an echo-svc domain over its grant channel",
    },
    CmdSpec {
        name: "irq-ping",
        usage: "irq-ping <id> <text>",
        help: "send text to an irq-echo domain and wake it with a virtual interrupt",
    },
    CmdSpec {
        name: "cpuid",
        usage: "cpuid",
        help: "query the hypervisor CPUID signature leaf",
    },
    CmdSpec {
        name: "pci-ls",
        usage: "pci-ls",
        help: "list PCI bus 0 devices",
    },
    CmdSpec {
        name: "virtio-test",
        usage: "virtio-test",
        help: "run a domU that exercises virtio-blk and virtio-console",
    },
    CmdSpec {
        name: "vm-list",
        usage: "vm-list",
        help: "list domains",
    },
    CmdSpec {
        name: "vm-run",
        usage: "vm-run [id]",
        help: "run ready domains",
    },
    CmdSpec {
        name: "vm-kill",
        usage: "vm-kill <id>",
        help: "destroy a domain and free its memory",
    },
];

fn errmsg(r: i64) -> CmdError {
    CmdError::Msg(match r {
        -1 => "permission denied",
        -2 => "no such domain",
        -12 => "out of memory",
        -16 => "domain busy",
        -22 => "invalid argument",
        _ => "hypercall failed",
    })
}

fn sysinfo() -> Result<SysInfo, CmdError> {
    let r = hc(Hc::SysInfo, SYSINFO_GPA, 0);
    if r < 0 {
        return Err(errmsg(r));
    }
    // SAFETY: SYSINFO_GPA is identity-mapped dom0 RAM the hypervisor just filled with a
    // repr(C) SysInfo; nothing else aliases it.
    Ok(unsafe { core::ptr::read_volatile(SYSINFO_GPA as *const SysInfo) })
}

/// Reads up to `MAX_DOMS` live domains into `out`; returns the count.
fn dom_list(out: &mut [Option<DomInfo>; MAX_DOMS]) -> Result<usize, CmdError> {
    let n = hc(Hc::DomList, DOMLIST_GPA, MAX_DOMS as u64);
    if n < 0 {
        return Err(errmsg(n));
    }
    let n = (n as usize).min(MAX_DOMS);
    for (i, slot) in out.iter_mut().enumerate().take(n) {
        let at = DOMLIST_GPA + (i * size_of::<DomInfo>()) as u64;
        // SAFETY: DOMLIST_GPA holds MAX_DOMS DomInfo entries in identity-mapped dom0 RAM; the
        // hypervisor wrote the first `n` of them.
        *slot = Some(unsafe { core::ptr::read_volatile(at as *const DomInfo) });
    }
    Ok(n)
}

fn name_str(name: &[u8; 16]) -> &str {
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    core::str::from_utf8(&name[..end]).unwrap_or("?")
}

fn state_str(s: u32) -> &'static str {
    match DomState::from_u32(s) {
        Some(DomState::Created) => "created",
        Some(DomState::Running) => "running",
        Some(DomState::Paused) => "paused",
        Some(DomState::Dying) => "dying",
        None => "unknown",
    }
}

fn payload(kind: &str) -> Option<(u64, u64)> {
    let (s, e) = match kind {
        "hello" => (&raw const hello_start, &raw const hello_end),
        "npf" => (&raw const npf_start, &raw const npf_end),
        "spin" => (&raw const spin_start, &raw const spin_end),
        "echo-svc" => (&raw const echo_start, &raw const echo_end),
        "irq-echo" => (&raw const irq_start, &raw const irq_end),
        "virtio-test" => (&raw const virtio_start, &raw const virtio_end),
        _ => return None,
    };
    Some((s as u64, e as u64 - s as u64))
}

/// Read a 32-bit PCI config register of bus 0, function 0 via ports 0xCF8/0xCFC.
fn pci_read(dev: u32, reg: u32) -> u32 {
    let addr = 0x8000_0000 | (dev << 11) | (reg & 0xFC);
    let v: u32;
    // SAFETY: port I/O to the PCI config ports is intercepted and emulated by the
    // hypervisor (docs/VIRTIO.md); it touches no dom0 memory.
    unsafe {
        asm!("out dx, eax", in("dx") 0x0CF8u16, in("eax") addr, options(nostack));
        asm!("in eax, dx", in("dx") 0x0CFCu16, out("eax") v, options(nostack));
    }
    v
}

fn parse_id(s: &str) -> Result<u64, CmdError> {
    s.parse::<u32>()
        .map(u64::from)
        .map_err(|_| CmdError::Msg("no such domain"))
}

pub struct Dom0Backend {
    /// `(domid, grant_ref)` of each live echo-svc domain (0 = free slot).
    echo: [(u32, u32); MAX_DOMS],
    /// Same for irq-echo domains.
    irq: [(u32, u32); MAX_DOMS],
    /// Next grant_ref the hypervisor will hand out (global, monotonic, starts at 1).
    next_ref: u32,
}

impl Dom0Backend {
    pub const fn new() -> Self {
        Dom0Backend {
            echo: [(0, 0); MAX_DOMS],
            irq: [(0, 0); MAX_DOMS],
            next_ref: 1,
        }
    }

    fn vm_create(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        if args.is_empty() || args.len() > 2 {
            return Err(CmdError::Usage);
        }
        let kind = args[0];
        let (src, len) = payload(kind).ok_or(CmdError::Usage)?;
        let mut name = [0u8; 16];
        if let Some(n) = args.get(1) {
            let n = n.as_bytes();
            let l = n.len().min(15);
            name[..l].copy_from_slice(&n[..l]);
        }
        let req = DomCreate {
            abi: ABI_VERSION,
            flags: 0,
            mem_pages: CHILD_PAGES,
            nr_vcpus: 1,
            _pad: 0,
            name,
        };
        // SAFETY: DOMCREATE_GPA is identity-mapped dom0 RAM reserved for this request.
        unsafe { core::ptr::write_volatile(DOMCREATE_GPA as *mut DomCreate, req) };
        let id = hc(Hc::DomCreate, DOMCREATE_GPA, 0);
        if id < 0 {
            return Err(errmsg(id));
        }
        let build = DomBuild {
            domid: id as u32,
            kind: ImageKind::Flat as u32,
            src_gpa: src,
            src_len: len,
            load_gpa: CHILD_LOAD_GPA,
        };
        // SAFETY: DOMBUILD_GPA is identity-mapped dom0 RAM reserved for this request.
        unsafe { core::ptr::write_volatile(DOMBUILD_GPA as *mut DomBuild, build) };
        let r = hc(Hc::DomBuild, DOMBUILD_GPA, 0);
        if r < 0 {
            hc(Hc::DomDestroy, id as u64, 0);
            return Err(errmsg(r));
        }
        if kind == "echo-svc" {
            // One slice so the guest initialises its rings and offers its grant.
            let r = hc(Hc::DomUnpause, id as u64, 0);
            if r < 0 {
                hc(Hc::DomDestroy, id as u64, 0);
                return Err(errmsg(r));
            }
            // Only echo-svc offers grants, so the hypervisor's global counter is mirrored here.
            if let Some(slot) = self.echo.iter_mut().find(|e| e.0 == 0) {
                *slot = (id as u32, self.next_ref);
            }
            self.next_ref += 1;
        }
        if kind == "irq-echo" {
            // One slice so the guest sets up its IDT, grant and event binding, then halts.
            let r = hc(Hc::DomUnpause, id as u64, 0);
            if r < 0 {
                hc(Hc::DomDestroy, id as u64, 0);
                return Err(errmsg(r));
            }
            if let Some(slot) = self.irq.iter_mut().find(|e| e.0 == 0) {
                *slot = (id as u32, self.next_ref);
            }
            self.next_ref += 1;
        }
        // The hypervisor picks "d<id>" for an empty name, so read the real one back.
        let mut list = [None; MAX_DOMS];
        let n = dom_list(&mut list)?;
        let found = list[..n].iter().flatten().find(|d| d.id == id as u32);
        let shown = found.map(|d| name_str(&d.name)).unwrap_or("?");
        let _ = writeln!(out, "created domain {} ({}) payload={}", id, shown, kind);
        Ok(())
    }

    fn pci_ls(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        if !args.is_empty() {
            return Err(CmdError::Usage);
        }
        for dev in 0..8u32 {
            let id = pci_read(dev, 0);
            if id & 0xFFFF == 0xFFFF {
                continue;
            }
            let (vendor, device) = (id & 0xFFFF, id >> 16);
            let name = match (vendor, device) {
                (0x1AF4, 0x1003) => "virtio-console",
                (0x1AF4, 0x1001) => "virtio-blk",
                _ => "unknown",
            };
            let _ = write!(
                out,
                "00:{:02x}.0 {:04x}:{:04x} {}",
                dev, vendor, device, name
            );
            if vendor == 0x1AF4 {
                let _ = write!(
                    out,
                    " bar0={:#x} irq={:#x}",
                    pci_read(dev, 0x10) & !3,
                    pci_read(dev, 0x3C) & 0xFF
                );
            }
            let _ = writeln!(out);
        }
        Ok(())
    }

    fn virtio_test(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        if !args.is_empty() {
            return Err(CmdError::Usage);
        }
        let (src, len) = payload("virtio-test").ok_or(CmdError::Usage)?;
        let mut name = [0u8; 16];
        name[..11].copy_from_slice(b"virtio-test");
        let req = DomCreate {
            abi: ABI_VERSION,
            flags: 0,
            mem_pages: CHILD_PAGES,
            nr_vcpus: 1,
            _pad: 0,
            name,
        };
        // SAFETY: DOMCREATE_GPA is identity-mapped dom0 RAM reserved for this request.
        unsafe { core::ptr::write_volatile(DOMCREATE_GPA as *mut DomCreate, req) };
        let id = hc(Hc::DomCreate, DOMCREATE_GPA, 0);
        if id < 0 {
            return Err(errmsg(id));
        }
        let build = DomBuild {
            domid: id as u32,
            kind: ImageKind::Flat as u32,
            src_gpa: src,
            src_len: len,
            load_gpa: CHILD_LOAD_GPA,
        };
        // SAFETY: DOMBUILD_GPA is identity-mapped dom0 RAM reserved for this request.
        unsafe { core::ptr::write_volatile(DOMBUILD_GPA as *mut DomBuild, build) };
        let r = hc(Hc::DomBuild, DOMBUILD_GPA, 0);
        if r < 0 {
            hc(Hc::DomDestroy, id as u64, 0);
            return Err(errmsg(r));
        }
        // The guest offers its result page as the next global grant ref.
        let grant_ref = self.next_ref;
        self.next_ref += 1;
        let mut blk = [0u8; 16];
        let mut con = [0u8; 17];
        let (mut blk_ok, mut con_ok, mut done) = (false, false, false);
        for _ in 0..16 {
            if hc(Hc::DomUnpause, id as u64, 0) < 0 {
                break;
            }
            let req = GrantMapReq {
                owner_domid: id as u32,
                grant_ref,
                local_gpa: FOREIGN_GPA,
            };
            // SAFETY: GRANTREQ_GPA is identity-mapped dom0 RAM reserved for this request.
            unsafe { core::ptr::write_volatile(GRANTREQ_GPA as *mut GrantMapReq, req) };
            if hc(Hc::GrantMap, GRANTREQ_GPA, 0) < 0 {
                continue;
            }
            let rd = |off: u64| {
                // SAFETY: GrantMap succeeded, so FOREIGN_GPA is a mapped 4 KiB page.
                unsafe { core::ptr::read_volatile((FOREIGN_GPA + off) as *const u8) }
            };
            let word =
                |off: u64| u32::from_le_bytes([rd(off), rd(off + 1), rd(off + 2), rd(off + 3)]);
            if word(0) == 0x454E_4F44 {
                done = true;
                blk_ok = word(4) == 1;
                con_ok = word(8) == 1;
                for (i, b) in blk.iter_mut().enumerate() {
                    *b = rd(0x10 + i as u64);
                }
                for (i, b) in con.iter_mut().enumerate() {
                    *b = rd(0x40 + i as u64);
                }
            }
            hc(Hc::GrantUnmap, FOREIGN_GPA, 0);
            if done {
                break;
            }
        }
        hc(Hc::DomDestroy, id as u64, 0);
        if !done {
            return Err(CmdError::Msg("virtio-test did not finish"));
        }
        if blk_ok {
            let n = blk.iter().position(|&b| b == 0).unwrap_or(blk.len());
            let _ = writeln!(
                out,
                "virtio-blk ok: sector0={}",
                core::str::from_utf8(&blk[..n]).unwrap_or("?")
            );
        } else {
            let _ = writeln!(out, "virtio-blk FAILED");
        }
        if con_ok {
            let _ = writeln!(
                out,
                "virtio-console tx: {}",
                core::str::from_utf8(&con).unwrap_or("?")
            );
        } else {
            let _ = writeln!(out, "virtio-console FAILED");
        }
        Ok(())
    }

    fn vm_list(&mut self, out: &mut dyn Write) -> Result<(), CmdError> {
        let mut list = [None; MAX_DOMS];
        let n = dom_list(&mut list)?;
        let _ = writeln!(out, "ID NAME STATE PAGES");
        for d in list[..n].iter().flatten() {
            let _ = writeln!(
                out,
                "{} {} {} {}",
                d.id,
                name_str(&d.name),
                state_str(d.state),
                d.mem_pages
            );
        }
        Ok(())
    }

    fn vm_run(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        match args {
            [id] => {
                let id = parse_id(id)?;
                let r = hc(Hc::DomUnpause, id, 0);
                if r < 0 {
                    return Err(errmsg(r));
                }
            }
            [] => {
                let mut list = [None; MAX_DOMS];
                let n = dom_list(&mut list)?;
                let mut ran = false;
                for d in list[..n].iter().flatten() {
                    let runnable = matches!(
                        DomState::from_u32(d.state),
                        Some(DomState::Created | DomState::Paused)
                    );
                    // dom0 itself is Running, so it is skipped here.
                    if runnable && hc(Hc::DomUnpause, d.id as u64, 0) >= 0 {
                        ran = true;
                    }
                }
                if !ran {
                    let _ = writeln!(out, "nothing to run");
                }
            }
            _ => return Err(CmdError::Usage),
        }
        Ok(())
    }

    fn chan_ping(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        self.ping(args, out, false)
    }

    fn irq_ping(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        self.ping(args, out, true)
    }

    fn cpuid(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        if !args.is_empty() {
            return Err(CmdError::Usage);
        }
        // The hypervisor intercepts and emulates CPUID.
        let r = core::arch::x86_64::__cpuid(0x4000_0000);
        let mut sig = [0u8; 12];
        sig[0..4].copy_from_slice(&r.ebx.to_le_bytes());
        sig[4..8].copy_from_slice(&r.ecx.to_le_bytes());
        sig[8..12].copy_from_slice(&r.edx.to_le_bytes());
        let _ = writeln!(
            out,
            "cpuid: leaf=0x40000000 sig={} max=0x{:x}",
            core::str::from_utf8(&sig).unwrap_or("?"),
            r.eax
        );
        Ok(())
    }

    fn ping(&mut self, args: &[&str], out: &mut dyn Write, irq: bool) -> Result<(), CmdError> {
        let [id, text] = args else {
            return Err(CmdError::Usage);
        };
        let id = parse_id(id)?;
        let table = if irq { &self.irq } else { &self.echo };
        let grant_ref =
            table
                .iter()
                .find(|e| e.0 as u64 == id)
                .map(|e| e.1)
                .ok_or(CmdError::Msg(if irq {
                    "not an irq-echo domain"
                } else {
                    "not an echo-svc domain"
                }))?;
        let req = GrantMapReq {
            owner_domid: id as u32,
            grant_ref,
            local_gpa: FOREIGN_GPA,
        };
        // SAFETY: GRANTREQ_GPA is identity-mapped dom0 RAM reserved for this request.
        unsafe { core::ptr::write_volatile(GRANTREQ_GPA as *mut GrantMapReq, req) };
        let r = hc(Hc::GrantMap, GRANTREQ_GPA, 0);
        if r < 0 {
            return Err(errmsg(r));
        }
        let mut reply = [0u8; REPLY_MAX];
        let res = Self::exchange(id, text.as_bytes(), &mut reply, irq);
        hc(Hc::GrantUnmap, FOREIGN_GPA, 0);
        let n = res?;
        let _ = writeln!(
            out,
            "{}-ping reply: {}",
            if irq { "irq" } else { "chan" },
            core::str::from_utf8(&reply[..n]).unwrap_or("?")
        );
        Ok(())
    }

    /// With the grant page mapped at `FOREIGN_GPA`: send `msg`, run the service, read the reply.
    fn exchange(id: u64, msg: &[u8], reply: &mut [u8], irq: bool) -> Result<usize, CmdError> {
        // SAFETY: GrantMap succeeded, so FOREIGN_GPA is a mapped 4 KiB page; the echo-svc peer
        // is the only other party and the rings are SPSC with dom0 as request producer.
        let Some((req, resp)) = (unsafe { hvchan::Channel::from_page(FOREIGN_GPA as *mut u8) })
        else {
            return Err(CmdError::Msg("channel not initialised"));
        };
        req.try_send(msg)
            .map_err(|_| CmdError::Msg("message too large or channel full"))?;
        if irq {
            let r = hc(Hc::EventSend, id, 0);
            if r < 0 {
                return Err(errmsg(r));
            }
        }
        let r = hc(Hc::DomUnpause, id, 0);
        if r < 0 {
            return Err(errmsg(r));
        }
        match resp.try_recv(reply) {
            Ok(Some(n)) => Ok(n),
            Ok(None) => Err(CmdError::Msg("no reply")),
            Err(_) => Err(CmdError::Msg("bad reply")),
        }
    }

    fn vm_kill(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        let [id] = args else {
            return Err(CmdError::Usage);
        };
        let id = parse_id(id)?;
        let r = hc(Hc::DomDestroy, id, 0);
        if r < 0 {
            return Err(errmsg(r));
        }
        for e in self.echo.iter_mut().filter(|e| e.0 as u64 == id) {
            *e = (0, 0);
        }
        for e in self.irq.iter_mut().filter(|e| e.0 as u64 == id) {
            *e = (0, 0);
        }
        let _ = writeln!(out, "killed domain {}", id);
        Ok(())
    }
}

impl Backend for Dom0Backend {
    fn commands(&self) -> &'static [CmdSpec] {
        COMMANDS
    }

    fn execute(&mut self, name: &str, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        match name {
            "vm-create" => self.vm_create(args, out),
            "vm-list" if args.is_empty() => self.vm_list(out),
            "vm-run" => self.vm_run(args, out),
            "vm-kill" => self.vm_kill(args, out),
            "chan-ping" => self.chan_ping(args, out),
            "irq-ping" => self.irq_ping(args, out),
            "cpuid" => self.cpuid(args, out),
            "pci-ls" => self.pci_ls(args, out),
            "virtio-test" => self.virtio_test(args, out),
            "sys-info" | "mem" if !args.is_empty() => Err(CmdError::Usage),
            "sys-info" => {
                let s = sysinfo()?;
                let _ = writeln!(
                    out,
                    "abi={} hv={} cpus={} free={} total={}",
                    s.abi, s.hv_version, s.nr_cpus, s.pool_free_pages, s.total_pages
                );
                Ok(())
            }
            "mem" => {
                let s = sysinfo()?;
                let _ = writeln!(
                    out,
                    "mem: free={} total={}",
                    s.pool_free_pages, s.total_pages
                );
                Ok(())
            }
            _ => Err(CmdError::Usage),
        }
    }
}

/// Interactive loop: never returns; `quit` prints "bye" and shuts the hypervisor down.
pub fn run() -> ! {
    let mut out = Console::new();
    let mut be = Dom0Backend::new();
    let mut ed = LineEditor::new();
    let _ = out.write_str("dom0> ");
    loop {
        out.flush();
        let n = hc(Hc::ConsoleRead, READ_GPA, CHUNK as u64);
        if n <= 0 {
            hc(Hc::SchedYield, 0, 0);
            continue;
        }
        for i in 0..n as u64 {
            // SAFETY: READ_GPA is identity-mapped dom0 RAM; the hypervisor wrote `n` bytes there.
            let b = unsafe { core::ptr::read_volatile((READ_GPA + i) as *const u8) };
            match ed.feed(b, &mut out) {
                Feed::Pending => {}
                Feed::Line => {
                    if hvsh::dispatch(ed.line(), &mut be, &mut out) == Outcome::Quit {
                        let _ = out.write_str("bye\n");
                        out.flush();
                        hc(Hc::Shutdown, 0, 0);
                        loop {
                            // SAFETY: halting the vCPU has no memory effects.
                            unsafe { asm!("hlt") };
                        }
                    }
                    let _ = out.write_str("dom0> ");
                }
                Feed::Interrupt => {
                    let _ = out.write_str("dom0> ");
                }
                Feed::Eof => {}
            }
        }
    }
}
