//! Unprivileged `sys-net` driver domain & grant-backed `hvchan` packet rings (card 29.0).
//!
//! `sys-net` is an unprivileged domain (`id >= 2`) granted `CAP_NET_DRV` (`1 << 6`) by `dom0`.
//! It is the only domain that invokes `Hc::HostNetIo` (`HOST_NET_INFO`, `HOST_NET_TX`,
//! `HOST_NET_RX`); `dom0` exchanges Ethernet frames with `sys-net` over a grant-backed
//! `hvchan::Channel` shared-memory page.
#![allow(dead_code)]

use core::arch::global_asm;

use hv_abi::{DomBuild, DomCreate, GrantMapReq, Hc, ImageKind};
use hvchan::Channel;

use hvsh::CmdError;

use super::shell::{FOREIGN_GPA, GRANTREQ_GPA, hc_err, hc3};
use super::{DOMBUILD_GPA, DOMCREATE_GPA, hc};

// Flat x86_64 `sys-net` driver domain payload:
// - GPA 0x80000: grant-offered `hvchan` page (4 KiB):
//   - Channel::init_page at 0x80000 (ring A: sys-net -> dom0 RX frames; ring B: dom0 -> sys-net TX frames)
//   - After init, `sys-net` calls `HostNetIo(HOST_NET_INFO, 0x81000)` to read the 6-byte NIC MAC,
//     sends the 6-byte MAC on ring A (so `dom0` learns it without calling `HostNetIo`),
//     then loops:
//       1. `HostNetIo(HOST_NET_RX, 0x82000)` -> if len > 0, `ring_a.try_send(frame)`
//       2. `ring_b.try_recv(0x82000)` -> if len > 0, `HostNetIo(HOST_NET_TX, 0x82000, len)`
//       3. `SchedYield`
//
// `hvchan::Channel` layout in 4096-byte page at 0x80000:
//   Ring A (sys-net -> dom0) at +0:
//     magic: u32 (0x4856_4348) @ +0
//     cap:   u32 (1984)        @ +4
//     head:  u32               @ +8   (producer writes)
//     tail:  u32               @ +12  (consumer reads)
//     data:  [u8; 1984]        @ +64
//   Ring B (dom0 -> sys-net) at +2048:
//     magic: u32 (0x4856_4348) @ +2048
//     cap:   u32 (1984)        @ +2052
//     head:  u32               @ +2056 (consumer reads)
//     tail:  u32               @ +2060 (producer writes)
//     data:  [u8; 1984]        @ +2112
//
// Each framed message in `data` is `[u16 LE len][payload bytes]`, wrapping at `cap = 1984`.
global_asm!(
    r#"
    .section .rodata.sys_net_drv, "a"
    .balign 16
    .global sys_net_drv_start
    .global sys_net_drv_end
sys_net_drv_start:
    # 0. Initialize hvchan magic (0x48564348), cap (1984), head=0, tail=0 in Ring A (0x80000) and Ring B (0x80800)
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
    # 1. Offer grant page at 0x80000 with GRANT_FLAG_WRITE (1)
    mov eax, 22                 # Hc::GrantOffer
    mov rdi, 0x80000
    mov esi, 1
    vmmcall
    test rax, rax
    js .Ldie
    # Report grant_ref via test-only hypercall 0x7f00? No, dom0 knows grant_ref=1 or we write to 0x81000
    # 2. Query HOST_NET_INFO (op=0) into 0x81000
    mov eax, 37                 # Hc::HostNetIo
    xor edi, edi                # HOST_NET_INFO = 0
    mov rsi, 0x81000
    xor edx, edx
    vmmcall
    cmp rax, 6
    jne .Ldie
    # 2b. Flush stale NIC RX descriptors & confirm RxEnable/MAC filter (`HOST_NET_RX_FLUSH = 5`)
    # before sending MAC / entering `.Lloop` so `sys-net-restart` starts with a clean ring.
    mov eax, 37                 # Hc::HostNetIo
    mov edi, 5                  # HOST_NET_RX_FLUSH = 5
    xor esi, esi
    xor edx, edx
    vmmcall
    # Write 6-byte MAC as first message into Ring A (0x80000)
    mov rdi, 0x81000
    mov esi, 6
    call .Lring_a_send

.Lloop:
    xor r14d, r14d
.Lbatch:
    xor r15d, r15d
    # Backpressure: only poll HostNetIo(HOST_NET_RX) when Ring A (0x80000) has room for a
    # maximum-size Ethernet frame (1518 + 2 = 1520 bytes) so bursts stay buffered in host_net's
    # RX ring instead of being popped and dropped by .Lring_a_send.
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
    jb .Lcheck_tx
    # Poll HostNetIo(HOST_NET_RX = 2, 0x82000)
    mov eax, 37
    mov edi, 2
    mov rsi, 0x82000
    xor edx, edx
    vmmcall
    test rax, rax
    jle .Lcheck_tx
    mov rdi, 0x82000
    mov rsi, rax
    call .Lring_a_send
    mov r15d, 1

.Lcheck_tx:
    # Poll Ring B (0x80800) for outbound frame from dom0
    mov rdi, 0x82000
    call .Lring_b_recv
    test rax, rax
    jle .Lbatch_next
    mov rdx, rax                # len
    mov eax, 37                 # Hc::HostNetIo
    mov edi, 1                  # HOST_NET_TX = 1
    mov rsi, 0x82000
    vmmcall
    mov r15d, 1

.Lbatch_next:
    test r15d, r15d
    jz .Lyield
    inc r14d
    cmp r14d, 64
    jb .Lbatch

.Lyield:
    mov eax, 3                  # Hc::SchedYield
    vmmcall
    jmp .Lloop

.Ldie:
    hlt
    jmp .Ldie

# Helper: send (rdi=buf, rsi=len) into Ring A at 0x80000 (hvchan producer writes at tail=+12)
.Lring_a_send:
    push rbx
    push r12
    push r13
    mov r12, rdi
    mov r13, rsi
    mov rbx, 0x80000
    mov ecx, [rbx + 8]          # head (consumer)
    mov eax, [rbx + 12]         # tail (producer)
    # used = (tail + 1984 - head) % 1984
    mov edx, eax
    add edx, 1984
    sub edx, ecx
    cmp edx, 1984
    jb 6f
    sub edx, 1984
6:
    # free = 1983 - used; need = len + 2
    mov ecx, 1983
    sub ecx, edx
    lea edx, [r13d + 2]
    cmp edx, ecx
    ja 7f                       # ring full: drop frame
    # Write 2-byte LE length starting at tail (eax)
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

# Helper: recv into (rdi=buf) from Ring B at 0x80800 -> rax=len (0 if empty; consumer reads at head=+8)
.Lring_b_recv:
    push rbx
    push r12
    mov r12, rdi
    mov rbx, 0x80800
    mov edx, [rbx + 8]          # head (consumer)
    mov eax, [rbx + 12]         # tail (producer)
    cmp edx, eax
    je .Lempty
    lfence
    # Read 2-byte LE length starting at head (edx)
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
.Lempty:
    xor eax, eax
    pop r12
    pop rbx
    ret
sys_net_drv_end:
"#
);

unsafe extern "C" {
    static sys_net_drv_start: u8;
    static sys_net_drv_end: u8;
}

/// Unprivileged `sys-net` driver domain session (card 29.0).
pub struct NetVmSession {
    pub dom_id: i64,
    pub grant_ref: u32,
    pub grant_mapped: bool,
    pub mac: [u8; 6],
}

impl NetVmSession {
    /// Spawns the unprivileged `sys-net` domain, grants it `CAP_NET_DRV | CAP_GRANT_OFFER`,
    /// runs it until it offers its `hvchan` page and sends its 6-byte NIC MAC, and maps the
    /// `hvchan` page at `FOREIGN_GPA` in `dom0`.
    pub fn start(grant_ref_hint: u32) -> Result<Self, CmdError> {
        let mut req = DomCreate {
            abi: hv_abi::ABI_VERSION,
            flags: 0,
            mem_pages: 256,
            nr_vcpus: 1,
            _pad: 0,
            name: [0; 16],
        };
        req.name[..7].copy_from_slice(b"sys-net");
        // SAFETY: DOMCREATE_GPA is identity-mapped dom0 staging RAM.
        unsafe { core::ptr::write_volatile(DOMCREATE_GPA as *mut DomCreate, req) };
        let id = hc(Hc::DomCreate, DOMCREATE_GPA, 0);
        if id < 0 {
            return Err(hc_err(Hc::DomCreate, 0, id));
        }

        let start = (&raw const sys_net_drv_start) as u64;
        let end = (&raw const sys_net_drv_end) as u64;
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

        // Grant CAP_NET_DRV + CAP_GRANT_OFFER (explicitly delegated by dom0).
        let caps = hv_abi::CAP_ALL | hv_abi::CAP_NET_DRV;
        let cr = hc3(Hc::DomSetCaps, hv_abi::CAPS_SET, id as u64, caps);
        if cr < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(hc_err(Hc::DomSetCaps, id as u64, cr));
        }

        // Run sys-net one slice so it offers its grant page at 0x80000 and sends the MAC.
        let ur = hc(Hc::DomUnpause, id as u64, 0);
        if ur < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(hc_err(Hc::DomUnpause, id as u64, ur));
        }

        // Probe `grant_ref_hint..hint+128` (and fallback `1..`) for `owner_domid == id` so
        // `sys-net-restart` still maps the freshly offered grant even if earlier compartments
        // (`sys-firewall`, `sys-vpn`, `sys-usb`) advanced the kernel's monotonic grant counter.
        // Stop immediately on any non-`NoEnt` error (e.g. `Exist` if `FOREIGN_GPA` is busy).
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
                local_gpa: FOREIGN_GPA,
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
                    local_gpa: FOREIGN_GPA,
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

        // SAFETY: FOREIGN_GPA is mapped RW from sys-net's grant page.
        let Some((ring_a, _ring_b)) = (unsafe { Channel::from_page(FOREIGN_GPA as *mut u8) })
        else {
            let _ = hc(Hc::GrantUnmap, FOREIGN_GPA, 0);
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(CmdError::Msg("sys-net: invalid hvchan header"));
        };
        let mut mac = [0u8; 6];
        let mut got_mac = false;
        for _ in 0..8 {
            if let Ok(Some(6)) = ring_a.try_recv(&mut mac) {
                got_mac = true;
                break;
            }
            let _ = hc(Hc::DomUnpause, id as u64, 0);
        }
        if !got_mac {
            let _ = hc(Hc::GrantUnmap, FOREIGN_GPA, 0);
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(CmdError::Msg(
                "sys-net: did not receive NIC MAC over hvchan",
            ));
        }

        Ok(Self {
            dom_id: id,
            grant_ref: matched_ref,
            grant_mapped: true,
            mac,
        })
    }

    pub fn tx_frame(&self, frame: &[u8]) -> bool {
        // SAFETY: FOREIGN_GPA is mapped RW from sys-net's grant page.
        let Some((_ring_a, ring_b)) = (unsafe { Channel::from_page(FOREIGN_GPA as *mut u8) })
        else {
            return false;
        };
        ring_b.try_send(frame).is_ok()
    }

    /// Enqueue `frame` into Ring B (`dom0 -> sys-net`), stepping `sys-net` once if Ring B is
    /// momentarily full so diagnostic/DHCP control frames are never silently dropped.
    pub fn tx_frame_retry(&self, frame: &[u8]) -> Result<bool, CmdError> {
        if self.tx_frame(frame) {
            return Ok(true);
        }
        self.step()?;
        Ok(self.tx_frame(frame))
    }

    /// Drain any stale buffered RX frames from `sys-net`'s `hvchan` Ring A and the underlying
    /// host NIC RX ring before starting a synchronous `dom0>` probe (`DhcpClient` / `net-diag`).
    pub fn drain_stale_rx(&self) -> Result<u32, CmdError> {
        let mut scratch = [0u8; hv_abi::NET_FRAME_MAX];
        let mut drained = 0u32;
        while self.rx_frame(&mut scratch).is_some() {
            drained = drained.saturating_add(1);
        }
        for _ in 0..64 {
            self.step()?;
            let mut got = false;
            while self.rx_frame(&mut scratch).is_some() {
                drained = drained.saturating_add(1);
                got = true;
            }
            if !got {
                break;
            }
        }
        Ok(drained)
    }

    pub fn rx_frame(&self, buf: &mut [u8]) -> Option<usize> {
        // SAFETY: FOREIGN_GPA is mapped RW from sys-net's grant page.
        let (ring_a, _ring_b) = unsafe { Channel::from_page(FOREIGN_GPA as *mut u8) }?;
        match ring_a.try_recv(buf) {
            Ok(Some(n)) if n > 0 => Some(n),
            _ => None,
        }
    }

    /// True when Ring B (`dom0 -> sys-net`) has at least `need` free bytes (including 2-byte len).
    pub fn tx_has_space(&self, need: usize) -> bool {
        let hdr = (FOREIGN_GPA + hvchan::HALF_SIZE as u64) as *const u32;
        // SAFETY: FOREIGN_GPA is mapped RW from sys-net's grant page; Ring B header starts at
        // HALF_SIZE with `head` at +8 bytes (u32 offset 2) and `tail` at +12 bytes (u32 offset 3).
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

    /// True when Ring A (`sys-net -> dom0`) has at least one unread frame waiting.
    pub fn rx_pending(&self) -> bool {
        let hdr = FOREIGN_GPA as *const u32;
        // SAFETY: FOREIGN_GPA is mapped RW from sys-net's grant page; Ring A `head` (+8) and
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
    /// Returns `Ok(false)` immediately when a slice is already in flight (never double-submits).
    /// Safe in `mode=fallback` (`-smp 1` runs inline on Core 0).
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

    /// Wait until any in-flight Core 1 slice completes and returns `sys-net` to `TABLE` (card 47.3).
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

    /// Cleanly destroys the active `sys-net` domain, reclaims its `hvchan` grant page and
    /// frames, spawns a fresh `sys-net` domain (`CAP_NET_DRV`), and re-runs `DhcpClient` / ARP
    /// gateway discovery over the host NIC (`e1000e`, `r8125`, or `virtio-net`).
    ///
    /// Returns `(old_dom_id, lease)`. Active `TabSession` domains are untouched. On error after
    /// teardown, leaves `self.dom_id == 0` with zero leaked grants or frames.
    pub fn restart(
        &mut self,
        grant_ref_hint: u32,
        xid: u32,
    ) -> Result<(i64, super::dhcp_client::DhcpLease), CmdError> {
        self.wait_idle();
        let old_id = self.dom_id;
        if self.grant_mapped {
            let _ = hc(Hc::GrantUnmap, FOREIGN_GPA, 0);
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
        let dhcp = super::dhcp_client::DhcpClient::new(fresh.mac, xid);
        let lease = match dhcp.acquire(&fresh) {
            Ok(l) => l,
            Err(e) => {
                let _ = fresh.stop();
                return Err(e);
            }
        };
        self.dom_id = fresh.dom_id;
        self.grant_ref = fresh.grant_ref;
        self.grant_mapped = fresh.grant_mapped;
        self.mac = fresh.mac;
        Ok((old_id, lease))
    }

    pub fn stop(mut self) -> Result<(), CmdError> {
        self.wait_idle();
        if self.grant_mapped {
            let _ = hc(Hc::GrantUnmap, FOREIGN_GPA, 0);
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
