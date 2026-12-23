//! Unprivileged `sys-firewall` egress compartment (card 43.1).
//!
//! `sys-firewall` is an unprivileged domain (`CAP_ALL`, **no** `CAP_NET_DRV`) spawned between
//! AppVM traffic and `sys-net`. It exposes a grant-backed `hvchan` page to `dom0` and relays
//! every egress frame it receives back on the reverse ring, so `dom0` can apply the declarative
//! per-zone firewall policy at the `sys-firewall` boundary and forward only allowed frames to
//! `sys-net`.
#![allow(dead_code)]

use core::arch::global_asm;

use hv_abi::{DomBuild, DomCreate, GrantMapReq, Hc, ImageKind};
use hvchan::Channel;

use hvsh::CmdError;

use super::shell::{GRANTREQ_GPA, hc_err, hc3};
use super::{DOMBUILD_GPA, DOMCREATE_GPA, hc};

/// Fixed dom0 virtual address where `sys-firewall`'s granted `hvchan` page is mapped.
/// Must not collide with `sys-net`'s `FOREIGN_GPA` (`0x0200_0000`).
const FW_GPA: u64 = 0x0200_1000;

// Flat x86_64 `sys-firewall` relay payload:
// - GPA 0x80000: grant-offered `hvchan` page (4 KiB):
//   - Ring A (sys-firewall -> dom0) at +0
//   - Ring B (dom0 -> sys-firewall) at +2048
//   - Loop: receive one framed message from Ring B (dom0 -> sys-firewall) into 0x82000,
//     relay the exact bytes back on Ring A (sys-firewall -> dom0), then SchedYield.
//     The domain has no host NIC access (`CAP_NET_DRV` is not granted).
global_asm!(
    r#"
    .section .rodata.sys_firewall_drv, "a"
    .balign 16
    .global sys_firewall_drv_start
    .global sys_firewall_drv_end
sys_firewall_drv_start:
    # Initialize hvchan magic (0x48564348), cap (1984), head=0, tail=0 in Ring A (0x80000) and Ring B (0x80800).
    mov eax, 0x48564348
    mov ecx, 1984
    xor edx, edx
    mov [0x80000], eax
    mov [0x80004], ecx
    mov [0x80008], edx
    mov [0x8000c], edx
    mov [0x80800], eax
    mov [0x80804], ecx
    mov [0x80808], edx
    mov [0x8080c], edx
    # Offer the grant page at 0x80000 with GRANT_FLAG_WRITE (1).
    mov eax, 22                 # Hc::GrantOffer
    mov rdi, 0x80000
    mov esi, 1
    vmmcall
    test rax, rax
    js .Lfw_die

.Lfw_loop:
    xor r14d, r14d
.Lfw_batch:
    # Backpressure: only pop a frame from Ring B (0x80800) when Ring A (0x80000) has room for a
    # maximum-size Ethernet frame (1518 + 2 = 1520 bytes) so bursts never drop frames.
    mov rbx, 0x80000
    mov ecx, [rbx + 8]          # Ring A head (consumer)
    mov eax, [rbx + 12]         # Ring A tail (producer)
    mov edx, eax
    add edx, 1984
    sub edx, ecx
    cmp edx, 1984
    jb 8f
    sub edx, 1984
8:
    mov ecx, 1983
    sub ecx, edx                # free bytes in Ring A
    cmp ecx, 1520
    jb .Lfw_yield
    # Receive one outbound frame from dom0 (Ring B) and echo it back on Ring A.
    mov rdi, 0x82000
    call .Lfw_ring_b_recv
    test rax, rax
    jle .Lfw_yield
    mov rdi, 0x82000
    mov rsi, rax
    call .Lfw_ring_a_send
    inc r14d
    cmp r14d, 64
    jb .Lfw_batch

.Lfw_yield:
    mov eax, 3                  # Hc::SchedYield
    vmmcall
    jmp .Lfw_loop

.Lfw_die:
    hlt
    jmp .Lfw_die

# Helper: send (rdi=buf, rsi=len) into Ring A at 0x80000 (hvchan producer writes at tail=+12).
.Lfw_ring_a_send:
    push rbx
    push r12
    push r13
    mov r12, rdi
    mov r13, rsi
    mov rbx, 0x80000
    mov ecx, [rbx + 8]          # head (consumer)
    mov eax, [rbx + 12]         # tail (producer)
    mov edx, eax
    add edx, 1984
    sub edx, ecx
    cmp edx, 1984
    jb 6f
    sub edx, 1984
6:
    mov ecx, 1983
    sub ecx, edx
    lea edx, [r13d + 2]
    cmp edx, ecx
    ja 7f                       # ring full: drop frame
    mov edx, eax
    mov [rbx + 64 + rdx], r13b
    inc edx
    cmp edx, 1984
    jb 1f
    xor edx, edx
1:
    mov ecx, r13d
    shr ecx, 8
    mov [rbx + 64 + rdx], cl
    inc edx
    cmp edx, 1984
    jb 2f
    xor edx, edx
2:
    xor r8d, r8d
3:
    cmp r8, r13
    jae 4f
    mov al, [r12 + r8]
    mov [rbx + 64 + rdx], al
    inc edx
    cmp edx, 1984
    jb 5f
    xor edx, edx
5:
    inc r8
    jmp 3b
4:
    mfence
    mov [rbx + 12], edx         # update tail (producer)
7:
    pop r13
    pop r12
    pop rbx
    ret

# Helper: recv into (rdi=buf) from Ring B at 0x80800 -> rax=len (0 if empty; consumer reads head=+8).
.Lfw_ring_b_recv:
    push rbx
    push r12
    mov r12, rdi
    mov rbx, 0x80800
    mov edx, [rbx + 8]          # head (consumer)
    mov eax, [rbx + 12]         # tail (producer)
    cmp edx, eax
    je .Lfw_empty
    lfence
    movzx ecx, byte ptr [rbx + 64 + rdx]
    inc edx
    cmp edx, 1984
    jb 1f
    xor edx, edx
1:
    movzx eax, byte ptr [rbx + 64 + rdx]
    shl eax, 8
    or ecx, eax                 # ecx = len
    inc edx
    cmp edx, 1984
    jb 2f
    xor edx, edx
2:
    xor r8d, r8d
3:
    cmp r8d, ecx
    jae 4f
    mov al, [rbx + 64 + rdx]
    mov [r12 + r8], al
    inc edx
    cmp edx, 1984
    jb 5f
    xor edx, edx
5:
    inc r8d
    jmp 3b
4:
    mfence
    mov [rbx + 8], edx          # update head (consumer)
    mov eax, ecx
    pop r12
    pop rbx
    ret
.Lfw_empty:
    xor eax, eax
    pop r12
    pop rbx
    ret
sys_firewall_drv_end:
"#
);

unsafe extern "C" {
    static sys_firewall_drv_start: u8;
    static sys_firewall_drv_end: u8;
}

/// Unprivileged `sys-firewall` compartment session (card 43.1).
pub struct FirewallVmSession {
    pub dom_id: i64,
    pub grant_ref: u32,
    pub grant_mapped: bool,
}

impl FirewallVmSession {
    /// Spawns the unprivileged `sys-firewall` flat domain, initializes its grant-backed
    /// `hvchan` relay page and maps it into `dom0` at [`FW_GPA`].
    pub fn start(grant_ref_hint: u32) -> Result<Self, CmdError> {
        let mut req = DomCreate {
            abi: hv_abi::ABI_VERSION,
            flags: 0,
            mem_pages: 256,
            nr_vcpus: 1,
            _pad: 0,
            name: [0; 16],
        };
        req.name[..12].copy_from_slice(b"sys-firewall");
        // SAFETY: DOMCREATE_GPA is identity-mapped dom0 staging RAM.
        unsafe { core::ptr::write_volatile(DOMCREATE_GPA as *mut DomCreate, req) };
        let id = hc(Hc::DomCreate, DOMCREATE_GPA, 0);
        if id < 0 {
            return Err(hc_err(Hc::DomCreate, 0, id));
        }

        let start = (&raw const sys_firewall_drv_start) as u64;
        let end = (&raw const sys_firewall_drv_end) as u64;
        let build = DomBuild {
            domid: id as u32,
            kind: ImageKind::Flat as u32,
            src_gpa: start,
            src_len: end - start,
            load_gpa: 0x1000,
        };
        // SAFETY: DOMBUILD_GPA is identity-mapped dom0 staging RAM.
        unsafe { core::ptr::write_volatile(DOMBUILD_GPA as *mut DomBuild, build) };
        let r = hc(Hc::DomBuild, DOMBUILD_GPA, 0);
        if r < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(hc_err(Hc::DomBuild, id as u64, r));
        }

        // Unprivileged compartment: CAP_ALL (grant-offer allowed) without CAP_NET_DRV.
        let cr = hc3(Hc::DomSetCaps, hv_abi::CAPS_SET, id as u64, hv_abi::CAP_ALL);
        if cr < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(hc_err(Hc::DomSetCaps, id as u64, cr));
        }

        // One slice so the domain initializes its rings and offers its grant page.
        let ur = hc(Hc::DomUnpause, id as u64, 0);
        if ur < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(hc_err(Hc::DomUnpause, id as u64, ur));
        }

        let mut matched_ref = 0u32;
        let mut mr = hv_abi::Errno::NoEnt as i64;
        for delta in 0..128u32 {
            let cand = grant_ref_hint.wrapping_add(delta);
            if cand == 0 {
                continue;
            }
            let map_req = GrantMapReq {
                owner_domid: id as u32,
                grant_ref: cand,
                local_gpa: FW_GPA,
            };
            // SAFETY: GRANTREQ_GPA is identity-mapped dom0 staging RAM.
            unsafe { core::ptr::write_volatile(GRANTREQ_GPA as *mut GrantMapReq, map_req) };
            mr = hc(Hc::GrantMap, GRANTREQ_GPA, 0);
            if mr >= 0 {
                matched_ref = cand;
                break;
            }
            if mr != hv_abi::Errno::NoEnt as i64 {
                break;
            }
        }
        if mr == hv_abi::Errno::NoEnt as i64 && grant_ref_hint > 1 {
            for cand in 1..grant_ref_hint.min(128) {
                let map_req = GrantMapReq {
                    owner_domid: id as u32,
                    grant_ref: cand,
                    local_gpa: FW_GPA,
                };
                // SAFETY: GRANTREQ_GPA is identity-mapped dom0 staging RAM.
                unsafe { core::ptr::write_volatile(GRANTREQ_GPA as *mut GrantMapReq, map_req) };
                mr = hc(Hc::GrantMap, GRANTREQ_GPA, 0);
                if mr >= 0 {
                    matched_ref = cand;
                    break;
                }
                if mr != hv_abi::Errno::NoEnt as i64 {
                    break;
                }
            }
        }
        if mr < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(hc_err(Hc::GrantMap, id as u64, mr));
        }

        // SAFETY: FW_GPA is mapped RW from sys-firewall's grant page.
        let valid = unsafe { Channel::from_page(FW_GPA as *mut u8) }.is_some();
        if !valid {
            let _ = hc(Hc::GrantUnmap, FW_GPA, 0);
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(CmdError::Msg("sys-firewall: invalid hvchan header"));
        }

        Ok(Self {
            dom_id: id,
            grant_ref: matched_ref,
            grant_mapped: true,
        })
    }

    pub fn tx_frame(&self, frame: &[u8]) -> bool {
        // SAFETY: FW_GPA is mapped RW from sys-firewall's grant page.
        let Some((_ring_a, ring_b)) = (unsafe { Channel::from_page(FW_GPA as *mut u8) }) else {
            return false;
        };
        ring_b.try_send(frame).is_ok()
    }

    pub fn rx_frame(&self, buf: &mut [u8]) -> Option<usize> {
        // SAFETY: FW_GPA is mapped RW from sys-firewall's grant page.
        let (ring_a, _ring_b) = unsafe { Channel::from_page(FW_GPA as *mut u8) }?;
        match ring_a.try_recv(buf) {
            Ok(Some(n)) if n > 0 => Some(n),
            _ => None,
        }
    }

    /// True when Ring B (`dom0 -> sys-firewall`) has at least `need` free bytes.
    pub fn tx_has_space(&self, need: usize) -> bool {
        let hdr = (FW_GPA + hvchan::HALF_SIZE as u64) as *const u32;
        // SAFETY: FW_GPA is mapped RW from sys-firewall's grant page; Ring B header starts at
        // HALF_SIZE with `head` (+8) and `tail` (+12).
        let (head, tail) = unsafe {
            (
                core::ptr::read_volatile(hdr.add(2)) as usize,
                core::ptr::read_volatile(hdr.add(3)) as usize,
            )
        };
        if head >= hvchan::DATA_CAP || tail >= hvchan::DATA_CAP {
            return false;
        }
        let used = (tail + hvchan::DATA_CAP - head) % hvchan::DATA_CAP;
        hvchan::DATA_CAP - 1 - used >= need
    }

    /// True when Ring A (`sys-firewall -> dom0`) has at least one echoed frame waiting.
    pub fn rx_pending(&self) -> bool {
        let hdr = FW_GPA as *const u32;
        // SAFETY: FW_GPA is mapped RW from sys-firewall's grant page; Ring A `head` (+8) and
        // `tail` (+12) are 4-byte aligned u32 header fields.
        let (head, tail) = unsafe {
            (
                core::ptr::read_volatile(hdr.add(2)),
                core::ptr::read_volatile(hdr.add(3)),
            )
        };
        head != tail
    }

    pub fn step(&self) -> Result<(), CmdError> {
        let r = hc(Hc::DomUnpause, self.dom_id as u64, 0);
        if r < 0 {
            Err(hc_err(Hc::DomUnpause, self.dom_id as u64, r))
        } else {
            Ok(())
        }
    }

    /// Non-blocking async kick onto Core 1 via `Hc::DomSmpRun(SMP_RUN_SUBMIT_SLICE)` (card 47.3).
    /// Returns `Ok(false)` when a slice is already in flight (never double-submits).
    pub fn kick_async(&self) -> Result<bool, CmdError> {
        let p = hc(Hc::DomSmpRun, hv_abi::SMP_RUN_POLL, self.dom_id as u64);
        if p == hv_abi::Errno::Busy as i64 {
            return Ok(false);
        }
        if p < 0 {
            return Err(hc_err(Hc::DomSmpRun, self.dom_id as u64, p));
        }
        let r = hc(
            Hc::DomSmpRun,
            hv_abi::SMP_RUN_SUBMIT_SLICE,
            self.dom_id as u64,
        );
        if r < 0 {
            Err(hc_err(Hc::DomSmpRun, self.dom_id as u64, r))
        } else {
            Ok(true)
        }
    }

    /// Wait until any in-flight Core 1 slice completes and returns `sys-firewall` to `TABLE`.
    pub fn wait_idle(&self) {
        if self.dom_id <= 0 {
            return;
        }
        for _ in 0..2_000_000u32 {
            let p = hc(Hc::DomSmpRun, hv_abi::SMP_RUN_POLL, self.dom_id as u64);
            if p != hv_abi::Errno::Busy as i64 {
                return;
            }
            let _ = hc(Hc::SchedYield, 0, 0);
        }
    }

    /// Sends one frame through the `sys-firewall` compartment and waits for the relayed copy.
    pub fn relay(&self, frame: &[u8], out: &mut [u8]) -> Result<Option<usize>, CmdError> {
        if !self.tx_frame(frame) {
            return Ok(None);
        }
        for _ in 0..16 {
            self.step()?;
            if let Some(n) = self.rx_frame(out) {
                return Ok(Some(n));
            }
        }
        Ok(None)
    }

    /// Destroys the active `sys-firewall` domain, reclaims its grant page, and spawns a fresh
    /// unprivileged compartment. Returns the old domain id.
    pub fn restart(&mut self, grant_ref_hint: u32) -> Result<i64, CmdError> {
        self.wait_idle();
        let old_id = self.dom_id;
        if self.grant_mapped {
            let _ = hc(Hc::GrantUnmap, FW_GPA, 0);
            self.grant_mapped = false;
        }
        if old_id > 0 {
            let r = hc(Hc::DomDestroy, old_id as u64, 0);
            self.dom_id = 0;
            self.grant_ref = 0;
            if r < 0 {
                return Err(hc_err(Hc::DomDestroy, old_id as u64, r));
            }
        }
        let fresh = Self::start(grant_ref_hint)?;
        self.dom_id = fresh.dom_id;
        self.grant_ref = fresh.grant_ref;
        self.grant_mapped = fresh.grant_mapped;
        Ok(old_id)
    }

    pub fn stop(mut self) -> Result<(), CmdError> {
        self.wait_idle();
        if self.grant_mapped {
            let _ = hc(Hc::GrantUnmap, FW_GPA, 0);
            self.grant_mapped = false;
        }
        if self.dom_id > 0 {
            let id = self.dom_id;
            self.dom_id = 0;
            self.grant_ref = 0;
            let r = hc(Hc::DomDestroy, id as u64, 0);
            if r < 0 {
                return Err(hc_err(Hc::DomDestroy, id as u64, r));
            }
        }
        Ok(())
    }
}
