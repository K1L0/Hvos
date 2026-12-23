//! Unprivileged `sys-vpn` WireGuard ProxyVM tunnel compartment (card 43.2).
//!
//! `sys-vpn` is an unprivileged domain (`CAP_ALL`, **no** `CAP_NET_DRV`) inserted between the
//! VPN-routed AppVM compartments (`[WORK]`, `[DISP]`, `[GUI]`, `[DEV]`) and `sys-firewall`,
//! so the full egress chain is `AppVM -> sys-vpn -> sys-firewall -> sys-net`. It exposes a
//! grant-backed `hvchan` page to `dom0` and relays every egress frame it receives back on the
//! reverse ring, so `dom0` can (a) apply the WireGuard-style ChaCha20-Poly1305 tunnel framing
//! at this boundary and (b) enforce the fail-closed **kill-switch**: when the tunnel is
//! down/disconnected (or unconfigured) `dom0` drops VPN-routed-zone frames *before* they can
//! reach `sys-firewall`/`sys-net` and logs each blocked leak to `sec-audit`.
//!
//! The domain itself carries no traffic key material and no `CAP_NET_DRV`: `dom0` is the sole
//! policy broker, and the compartment only proves that a frame must traverse this relay hop
//! (rather than bypass it) before it may reach the firewall/NIC.
#![allow(dead_code)]

use core::arch::global_asm;

use hv_abi::{DomBuild, DomCreate, GrantMapReq, Hc, ImageKind};
use hvchan::Channel;

use hvsh::CmdError;

use super::shell::{GRANTREQ_GPA, hc_err, hc3};
use super::{DOMBUILD_GPA, DOMCREATE_GPA, hc};

/// Fixed dom0 virtual address where `sys-vpn`'s granted `hvchan` page is mapped.
/// Must not collide with `sys-net`'s `FOREIGN_GPA` (`0x0200_0000`) or `sys-firewall`'s
/// `FW_GPA` (`0x0200_1000`).
const VPN_GPA: u64 = 0x0200_2000;

// Flat x86_64 `sys-vpn` relay payload (mirrors `sys-firewall`): the domain grants its
// `hvchan` page (ring A: sys-vpn -> dom0, ring B: dom0 -> sys-vpn) and loops receiving one
// framed message from Ring B and echoing the exact bytes back on Ring A. It holds no NIC
// access (`CAP_NET_DRV` is never granted) and no key material — the tunnel encapsulation
// (WireGuard `type`/counter header + ChaCha20-Poly1305 AEAD) lives in dom0's pure
// `vpn` module, and the kill-switch is enforced by dom0 at the relay boundary.
global_asm!(
    r#"
    .section .rodata.sys_vpn_drv, "a"
    .balign 16
    .global sys_vpn_drv_start
    .global sys_vpn_drv_end
sys_vpn_drv_start:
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
    mov eax, 22                 # Hc::GrantOffer
    mov rdi, 0x80000
    mov esi, 1
    vmmcall
    test rax, rax
    js .Lvpn_die

.Lvpn_loop:
    xor r14d, r14d
.Lvpn_batch:
    # Backpressure: only pop a frame from Ring B (0x80800) when Ring A (0x80000) has room for a
    # maximum-size WireGuard tunnel payload (1636 + 2 = 1638 bytes).
    mov rbx, 0x80000
    mov ecx, [rbx + 8]
    mov eax, [rbx + 12]
    mov edx, eax
    add edx, 1984
    sub edx, ecx
    cmp edx, 1984
    jb 8f
    sub edx, 1984
8:
    mov ecx, 1983
    sub ecx, edx
    cmp ecx, 1638
    jb .Lvpn_yield
    mov rdi, 0x82000
    call .Lvpn_ring_b_recv
    test rax, rax
    jle .Lvpn_yield
    mov rdi, 0x82000
    mov rsi, rax
    call .Lvpn_ring_a_send
    inc r14d
    cmp r14d, 64
    jb .Lvpn_batch

.Lvpn_yield:
    mov eax, 3                  # Hc::SchedYield
    vmmcall
    jmp .Lvpn_loop

.Lvpn_die:
    hlt
    jmp .Lvpn_die

# send (rdi=buf, rsi=len) into Ring A at 0x80000
.Lvpn_ring_a_send:
    push rbx
    push r12
    push r13
    mov r12, rdi
    mov r13, rsi
    mov rbx, 0x80000
    mov ecx, [rbx + 8]
    mov eax, [rbx + 12]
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
    ja 7f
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
    mov [rbx + 12], edx
7:
    pop r13
    pop r12
    pop rbx
    ret

# recv into (rdi=buf) from Ring B at 0x80800 -> rax=len
.Lvpn_ring_b_recv:
    push rbx
    push r12
    mov r12, rdi
    mov rbx, 0x80800
    mov edx, [rbx + 8]
    mov eax, [rbx + 12]
    cmp edx, eax
    je .Lvpn_empty
    lfence
    movzx ecx, byte ptr [rbx + 64 + rdx]
    inc edx
    cmp edx, 1984
    jb 1f
    xor edx, edx
1:
    movzx eax, byte ptr [rbx + 64 + rdx]
    shl eax, 8
    or ecx, eax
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
    mov [rbx + 8], edx
    mov eax, ecx
    pop r12
    pop rbx
    ret
.Lvpn_empty:
    xor eax, eax
    pop r12
    pop rbx
    ret
sys_vpn_drv_end:
"#
);

unsafe extern "C" {
    static sys_vpn_drv_start: u8;
    static sys_vpn_drv_end: u8;
}

/// Unprivileged `sys-vpn` tunnel compartment session (card 43.2).
pub struct VpnVmSession {
    pub dom_id: i64,
    pub grant_ref: u32,
    pub grant_mapped: bool,
}

impl VpnVmSession {
    /// Spawns the unprivileged `sys-vpn` flat domain, initializes its grant-backed `hvchan`
    /// relay page and maps it into `dom0` at [`VPN_GPA`].
    pub fn start(grant_ref_hint: u32) -> Result<Self, CmdError> {
        let mut req = DomCreate {
            abi: hv_abi::ABI_VERSION,
            flags: 0,
            mem_pages: 256,
            nr_vcpus: 1,
            _pad: 0,
            name: [0; 16],
        };
        req.name[..7].copy_from_slice(b"sys-vpn");
        // SAFETY: DOMCREATE_GPA is identity-mapped dom0 staging RAM.
        unsafe { core::ptr::write_volatile(DOMCREATE_GPA as *mut DomCreate, req) };
        let id = hc(Hc::DomCreate, DOMCREATE_GPA, 0);
        if id < 0 {
            return Err(hc_err(Hc::DomCreate, 0, id));
        }

        let start = (&raw const sys_vpn_drv_start) as u64;
        let end = (&raw const sys_vpn_drv_end) as u64;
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

        // Probe `grant_ref_hint..hint+128` (and fallback `1..`) for `owner_domid == id` so
        // interactive top-bar toggles still map `sys-vpn`'s offered grant even when earlier
        // compartments advanced the kernel's monotonic grant-ref counter ahead of the hint.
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
                local_gpa: VPN_GPA,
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
                    local_gpa: VPN_GPA,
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

        // SAFETY: VPN_GPA is mapped RW from sys-vpn's grant page.
        let valid = unsafe { Channel::from_page(VPN_GPA as *mut u8) }.is_some();
        if !valid {
            let _ = hc(Hc::GrantUnmap, VPN_GPA, 0);
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(CmdError::Msg("sys-vpn: invalid hvchan header"));
        }

        Ok(Self {
            dom_id: id,
            grant_ref: matched_ref,
            grant_mapped: true,
        })
    }

    pub fn tx_frame(&self, frame: &[u8]) -> bool {
        // SAFETY: VPN_GPA is mapped RW from sys-vpn's grant page.
        let Some((_ring_a, ring_b)) = (unsafe { Channel::from_page(VPN_GPA as *mut u8) }) else {
            return false;
        };
        ring_b.try_send(frame).is_ok()
    }

    pub fn rx_frame(&self, buf: &mut [u8]) -> Option<usize> {
        // SAFETY: VPN_GPA is mapped RW from sys-vpn's grant page.
        let (ring_a, _ring_b) = unsafe { Channel::from_page(VPN_GPA as *mut u8) }?;
        match ring_a.try_recv(buf) {
            Ok(Some(n)) if n > 0 => Some(n),
            _ => None,
        }
    }

    /// True when Ring B (`dom0 -> sys-vpn`) has at least `need` free bytes.
    pub fn tx_has_space(&self, need: usize) -> bool {
        let hdr = (VPN_GPA + hvchan::HALF_SIZE as u64) as *const u32;
        // SAFETY: VPN_GPA is mapped RW from sys-vpn's grant page; Ring B header starts at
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

    /// True when Ring A (`sys-vpn -> dom0`) has at least one echoed frame waiting.
    pub fn rx_pending(&self) -> bool {
        let hdr = VPN_GPA as *const u32;
        // SAFETY: VPN_GPA is mapped RW from sys-vpn's grant page; Ring A `head` (+8) and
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

    /// Wait until any in-flight Core 1 slice completes and returns `sys-vpn` to `TABLE`.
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

    /// Sends one frame through the `sys-vpn` tunnel compartment and waits for the relayed copy.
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

    /// Destroys the active `sys-vpn` domain, reclaims its grant page, and spawns a fresh
    /// unprivileged compartment. Returns the old domain id.
    pub fn restart(&mut self, grant_ref_hint: u32) -> Result<i64, CmdError> {
        self.wait_idle();
        let old_id = self.dom_id;
        if self.grant_mapped {
            let _ = hc(Hc::GrantUnmap, VPN_GPA, 0);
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
            let _ = hc(Hc::GrantUnmap, VPN_GPA, 0);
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
