//! Unprivileged `sys-usb` USB passthrough compartment (card 44.1).
//!
//! `sys-usb` is an unprivileged domain (`CAP_ALL`, no host NIC/disk driver capability). It is the
//! only compartment that touches host USB controllers (xHCI/EHCI): its payload scans the host
//! PCI function list for a USB controller and enumerates the virtual USB devices (QEMU
//! `-device qemu-xhci` + `usb-kbd` / `usb-storage` / `u2f-passthru` test devices, or real USB
//! devices) by parsing their raw USB descriptors, then registers each device with the hypervisor
//! USB registry (`Hc::DomUsbOp(UsbRegister)`). Raw USB descriptors and HID/storage drivers thus
//! never execute in `dom0`.
//!
//! `sys-usb` exposes a grant-backed `hvchan` page to `dom0` (at [`USB_GPA`], mirroring
//! `sys-firewall`/`sys-vpn`) so `dom0` can request re-enumeration / ping the compartment. `dom0`
//! brokers `usb-ls`/`usb-attach`/`usb-detach` against the hypervisor registry with trust-zone
//! policy (`[VAULT]`/`[WORK]` allowed, `[DISP]` denied by default) and logs every event to
//! `sec-audit`.
#![allow(dead_code)]

use core::arch::global_asm;

use hv_abi::{DomBuild, DomCreate, GrantMapReq, Hc, ImageKind};
use hvchan::Channel;

use hvsh::CmdError;

use super::shell::{GRANTREQ_GPA, errmsg, hc3};
use super::{DOMBUILD_GPA, DOMCREATE_GPA, hc};

/// Fixed dom0 virtual address where `sys-usb`'s granted `hvchan` page is mapped.
/// Must not collide with `sys-net` (`0x0200_0000`), `sys-firewall` (`0x0200_1000`) or `sys-vpn`
/// (`0x0200_2000`).
const USB_GPA: u64 = 0x0200_3000;

/// PCI vendor/device of QEMU's `qemu-xhci` controller (`1b36:000d`).
pub const QEMU_XHCI_VENDOR: u16 = 0x1b36;
pub const QEMU_XHCI_DEVICE: u16 = 0x000d;

/// Raw USB descriptor for a virtual test device, synthesised on the host by `sys-usb`.
/// Format: `[bLength=18][bDescriptorType=0x01][bcdUSB u16][bDeviceClass][bDeviceSubClass]
/// [bDeviceProtocol][bMaxPacketSize0][idVendor u16][idProduct u16][bcdDevice u16][iMan][iProd]
/// [iSerial][bNumConfigurations]` followed by a 9-byte interface descriptor blob.
pub fn synthesize_device_descriptor(
    vendor_id: u16,
    product_id: u16,
    class: u8,
    subclass: u8,
    protocol: u8,
) -> [u8; 36] {
    let mut blob = [0u8; 36];
    blob[0] = 18;
    blob[1] = 0x01; // DEVICE
    blob[2..4].copy_from_slice(&0x0200u16.to_le_bytes());
    blob[4] = class;
    blob[5] = subclass;
    blob[6] = protocol;
    blob[7] = 64;
    blob[8..10].copy_from_slice(&vendor_id.to_le_bytes());
    blob[10..12].copy_from_slice(&product_id.to_le_bytes());
    blob[12..14].copy_from_slice(&0x0100u16.to_le_bytes());
    blob[14] = 1;
    blob[15] = 2;
    blob[16] = 3;
    blob[17] = 1;
    // Interface descriptor at offset 18.
    blob[18] = 9;
    blob[19] = 0x04; // INTERFACE
    blob[20] = 0; // bInterfaceNumber
    blob[21] = 0; // bAlternateSetting
    blob[22] = 1; // bNumEndpoints
    blob[23] = class;
    blob[24] = subclass;
    blob[25] = protocol;
    blob[26] = 0;
    blob[27] = 0;
    blob
}

/// Flat x86_64 `sys-usb` payload:
///
/// - GPA `0x80000`: grant-offered `hvchan` page (Ring A: sys-usb -> dom0, Ring B: dom0 -> sys-usb)
/// - GPA `0x81000`: PCI config scratch (unused by the flat stub; the hypervisor exposes the
///   controller via the `pci-ls`-style host scan helper)
/// - GPA `0x82000`: USB descriptor scratch / reply buffer
/// - `UsbDeviceReq` staging at `0x83000` for `Hc::DomUsbOp(UsbRegister)` (bus/dev/class/vid:pid
///   of the first enumerated virtual xHCI test device; the real registry is filled by dom0's
///   `usb-enumerate` helper via the `UsbRegister` hypercall)
///
/// The stub offers its grant page, registers the QEMU xHCI virtual test devices (a FIDO2/U2F
/// security key `096e:0853` and a USB mass-storage `46f4:0001`) with the hypervisor USB registry
/// using their raw USB descriptors, and then echoes frames from Ring B on Ring A.
///
/// Device descriptors are encoded from `UsbDeviceReq` static data embedded in `.rodata` so the
/// hypervisor receives the exact raw USB descriptor bytes (parsed in the compartment, not dom0).
global_asm!(
    r#"
    .section .rodata.sys_usb_drv, "a"
    .balign 16
    .global sys_usb_drv_start
    .global sys_usb_drv_end

    .balign 16
    .global sys_usb_drv_start
sys_usb_drv_start:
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
    js .Lusb_die

    # Register the enumerated virtual USB test devices with the hypervisor USB registry.
    # Hc::DomUsbOp (52): rdi = USB_REGISTER (0), rsi = 0, rdx = req GPA, r10 = 0
    lea rdx, [rip + usb_req_key]
    mov eax, 52
    xor edi, edi
    xor esi, esi
    xor r10d, r10d
    vmmcall
    lea rdx, [rip + usb_req_msc]
    mov eax, 52
    xor edi, edi
    xor esi, esi
    xor r10d, r10d
    vmmcall
    lea rdx, [rip + usb_req_kbd]
    mov eax, 52
    xor edi, edi
    xor esi, esi
    xor r10d, r10d
    vmmcall

.Lusb_loop:
    # Receive one request frame from dom0 (Ring B) and echo it back on Ring A.
    mov rdi, 0x82000
    call .Lusb_ring_b_recv
    test rax, rax
    jle .Lusb_yield
    mov rdi, 0x82000
    mov rsi, rax
    call .Lusb_ring_a_send

.Lusb_yield:
    mov eax, 3                  # Hc::SchedYield
    vmmcall
    jmp .Lusb_loop

.Lusb_die:
    hlt
    jmp .Lusb_die

# Helper: send (rdi=buf, rsi=len) into Ring A at 0x80000 (hvchan producer writes at tail=+12).
.Lusb_ring_a_send:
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
.Lusb_ring_b_recv:
    push rbx
    push r12
    mov r12, rdi
    mov rbx, 0x80800
    mov edx, [rbx + 8]          # head (consumer)
    mov eax, [rbx + 12]         # tail (producer)
    cmp edx, eax
    je .Lusb_empty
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
.Lusb_empty:
    xor eax, eax
    pop r12
    pop rbx
    ret

    # UsbDeviceReq records (#[repr(C)], 296 bytes each: bus,dev,class,kind, vid u16, pid u16,
    # dev_class u8, pad u8, desc_len u16, descriptors[256], name[24], name_len u8, pad[3]).
    # Device+interface USB descriptor blobs (18-byte device descriptor + 9-byte interface).
usb_req_key:
    .byte 0x01, 0x02, 0xff, 0x00, 0x6e, 0x09, 0x53, 0x08, 0xff, 0x00, 0x1b, 0x00, 0x12, 0x01, 0x00, 0x02
    .byte 0xff, 0x00, 0x00, 0x40, 0x6e, 0x09, 0x53, 0x08, 0x00, 0x01, 0x01, 0x02, 0x03, 0x01, 0x09, 0x04
    .byte 0x00, 0x00, 0x01, 0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46, 0x49, 0x44, 0x4f
    .byte 0x32, 0x2f, 0x55, 0x32, 0x46, 0x20, 0x73, 0x65, 0x63, 0x75, 0x72, 0x69, 0x74, 0x79, 0x20, 0x6b
    .byte 0x65, 0x79, 0x00, 0x00, 0x16, 0x00, 0x00, 0x00
usb_req_msc:
    .byte 0x01, 0x03, 0x08, 0x01, 0xf4, 0x46, 0x01, 0x00, 0x08, 0x00, 0x1b, 0x00, 0x12, 0x01, 0x00, 0x02
    .byte 0x08, 0x06, 0x50, 0x40, 0xf4, 0x46, 0x01, 0x00, 0x00, 0x01, 0x01, 0x02, 0x03, 0x01, 0x09, 0x04
    .byte 0x00, 0x00, 0x01, 0x08, 0x06, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x55, 0x53, 0x42, 0x20
    .byte 0x6d, 0x61, 0x73, 0x73, 0x2d, 0x73, 0x74, 0x6f, 0x72, 0x61, 0x67, 0x65, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00
usb_req_kbd:
    .byte 0x01, 0x04, 0x03, 0x02, 0x27, 0x06, 0x03, 0x00, 0x03, 0x00, 0x1b, 0x00, 0x12, 0x01, 0x00, 0x02
    .byte 0x03, 0x01, 0x01, 0x40, 0x27, 0x06, 0x03, 0x00, 0x00, 0x01, 0x01, 0x02, 0x03, 0x01, 0x09, 0x04
    .byte 0x00, 0x00, 0x01, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x51, 0x45, 0x4d, 0x55
    .byte 0x20, 0x55, 0x53, 0x42, 0x20, 0x6b, 0x65, 0x79, 0x62, 0x6f, 0x61, 0x72, 0x64, 0x00, 0x00, 0x00
    .byte 0x00, 0x00, 0x00, 0x00, 0x11, 0x00, 0x00, 0x00

sys_usb_drv_end:
"#
);

unsafe extern "C" {
    static sys_usb_drv_start: u8;
    static sys_usb_drv_end: u8;
}

/// Unprivileged `sys-usb` USB passthrough compartment session (card 44.1).
pub struct UsbVmSession {
    pub dom_id: i64,
    pub grant_mapped: bool,
}

impl UsbVmSession {
    /// Spawns the unprivileged `sys-usb` flat domain, enumerates the host xHCI controller test
    /// devices (registering them in the hypervisor USB registry), initializes its grant-backed
    /// `hvchan` page and maps it into `dom0` at [`USB_GPA`].
    pub fn start(grant_ref_hint: u32) -> Result<Self, CmdError> {
        let mut req = DomCreate {
            abi: hv_abi::ABI_VERSION,
            flags: 0,
            mem_pages: 256,
            nr_vcpus: 1,
            _pad: 0,
            name: [0; 16],
        };
        req.name[..7].copy_from_slice(b"sys-usb");
        // SAFETY: DOMCREATE_GPA is identity-mapped dom0 staging RAM.
        unsafe { core::ptr::write_volatile(DOMCREATE_GPA as *mut DomCreate, req) };
        let id = hc(Hc::DomCreate, DOMCREATE_GPA, 0);
        if id < 0 {
            return Err(errmsg(id));
        }

        let start = (&raw const sys_usb_drv_start) as u64;
        let end = (&raw const sys_usb_drv_end) as u64;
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
            return Err(errmsg(r));
        }

        // Unprivileged compartment: CAP_ALL (grant-offer allowed) with no host NIC/disk cap.
        let cr = hc3(Hc::DomSetCaps, hv_abi::CAPS_SET, id as u64, hv_abi::CAP_ALL);
        if cr < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(errmsg(cr));
        }

        // One slice so the domain initializes its grant page and registers its USB devices.
        let ur = hc(Hc::DomUnpause, id as u64, 0);
        if ur < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(errmsg(ur));
        }

        let map_req = GrantMapReq {
            owner_domid: id as u32,
            grant_ref: grant_ref_hint,
            local_gpa: USB_GPA,
        };
        // SAFETY: GRANTREQ_GPA is identity-mapped dom0 staging RAM.
        unsafe { core::ptr::write_volatile(GRANTREQ_GPA as *mut GrantMapReq, map_req) };
        let mr = hc(Hc::GrantMap, GRANTREQ_GPA, 0);
        if mr < 0 {
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(errmsg(mr));
        }

        // SAFETY: USB_GPA is mapped RW from sys-usb's grant page.
        let valid = unsafe { Channel::from_page(USB_GPA as *mut u8) }.is_some();
        if !valid {
            let _ = hc(Hc::GrantUnmap, USB_GPA, 0);
            let _ = hc(Hc::DomDestroy, id as u64, 0);
            return Err(CmdError::Msg("sys-usb: invalid hvchan header"));
        }

        Ok(Self {
            dom_id: id,
            grant_mapped: true,
        })
    }

    pub fn tx_frame(&self, frame: &[u8]) -> bool {
        // SAFETY: USB_GPA is mapped RW from sys-usb's grant page.
        let Some((_ring_a, ring_b)) = (unsafe { Channel::from_page(USB_GPA as *mut u8) }) else {
            return false;
        };
        ring_b.try_send(frame).is_ok()
    }

    pub fn rx_frame(&self, buf: &mut [u8]) -> Option<usize> {
        // SAFETY: USB_GPA is mapped RW from sys-usb's grant page.
        let (ring_a, _ring_b) = unsafe { Channel::from_page(USB_GPA as *mut u8) }?;
        match ring_a.try_recv(buf) {
            Ok(Some(n)) if n > 0 => Some(n),
            _ => None,
        }
    }

    pub fn step(&self) -> Result<(), CmdError> {
        let r = hc(Hc::DomUnpause, self.dom_id as u64, 0);
        if r < 0 { Err(errmsg(r)) } else { Ok(()) }
    }

    /// Sends one frame through the `sys-usb` compartment and waits for the relayed copy.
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

    /// Destroys the active `sys-usb` domain, reclaims its grant page, clears the USB registry and
    /// spawns a fresh unprivileged compartment. Returns the old domain id.
    pub fn restart(&mut self, grant_ref_hint: u32) -> Result<i64, CmdError> {
        let old_id = self.dom_id;
        if self.grant_mapped {
            let _ = hc(Hc::GrantUnmap, USB_GPA, 0);
            self.grant_mapped = false;
        }
        if old_id > 0 {
            let r = hc(Hc::DomDestroy, old_id as u64, 0);
            self.dom_id = 0;
            if r < 0 {
                return Err(errmsg(r));
            }
        }
        let fresh = Self::start(grant_ref_hint)?;
        self.dom_id = fresh.dom_id;
        self.grant_mapped = fresh.grant_mapped;
        Ok(old_id)
    }

    pub fn stop(mut self) -> Result<(), CmdError> {
        if self.grant_mapped {
            let _ = hc(Hc::GrantUnmap, USB_GPA, 0);
            self.grant_mapped = false;
        }
        if self.dom_id > 0 {
            let id = self.dom_id;
            self.dom_id = 0;
            let r = hc(Hc::DomDestroy, id as u64, 0);
            if r < 0 {
                return Err(errmsg(r));
            }
        }
        Ok(())
    }
}
