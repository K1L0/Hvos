//! ACPI table listing via the RSDP.

/// Read a u8 from an HHDM-virtual address.
fn read_u8(addr: u64) -> u8 {
    unsafe { core::ptr::read_volatile(addr as *const u8) }
}

/// Read a u32 (little-endian) from an HHDM-virtual address.
fn read_u32(addr: u64) -> u32 {
    unsafe { core::ptr::read_volatile(addr as *const u32) }
}

/// Read a u64 (little-endian) from an HHDM-virtual address.
fn read_u64(addr: u64) -> u64 {
    unsafe { core::ptr::read_volatile(addr as *const u64) }
}

/// Sanitize a 4-byte signature, replacing non-ASCII bytes with '?'.
fn sanitize_sig(sig: [u8; 4]) -> [u8; 4] {
    [
        if sig[0].is_ascii() { sig[0] } else { b'?' },
        if sig[1].is_ascii() { sig[1] } else { b'?' },
        if sig[2].is_ascii() { sig[2] } else { b'?' },
        if sig[3].is_ascii() { sig[3] } else { b'?' },
    ]
}

/// List the ACPI tables reachable from the RSDP.
///
/// # Safety
///
/// `rsdp_addr` must be a valid RSDP address (physical or HHDM-virtual), and
/// `hhdm` must be the HHDM offset. The caller must ensure the memory is
/// mapped and readable.
pub unsafe fn list_tables(rsdp_addr: u64, hhdm: u64) {
    // The RSDP address may be physical (base revision 3) or HHDM-virtual.
    let rsdp_virt = if rsdp_addr < hhdm {
        rsdp_addr + hhdm
    } else {
        rsdp_addr
    };

    // RSDP layout:
    //   0:  signature "RSD PTR " (8 bytes)
    //   15: revision u8
    //   16: rsdt_addr u32
    //   24: xsdt_addr u64
    let sig = [
        read_u8(rsdp_virt),
        read_u8(rsdp_virt + 1),
        read_u8(rsdp_virt + 2),
        read_u8(rsdp_virt + 3),
        read_u8(rsdp_virt + 4),
        read_u8(rsdp_virt + 5),
        read_u8(rsdp_virt + 6),
        read_u8(rsdp_virt + 7),
    ];
    if sig != *b"RSD PTR " {
        crate::serial_println!("[acpi] bad RSDP signature");
        return;
    }
    let revision = read_u8(rsdp_virt + 15);
    let rsdt_addr = read_u32(rsdp_virt + 16) as u64;
    let xsdt_addr = read_u64(rsdp_virt + 24);

    // Report the physical address (strip the HHDM offset if the address was virtual).
    let rsdp_phys = if rsdp_addr >= hhdm {
        rsdp_addr - hhdm
    } else {
        rsdp_addr
    };
    crate::serial_println!("[acpi] rsdp at 0x{:x} rev={}", rsdp_phys, revision);

    // Choose XSDT (ACPI 2.0+) or RSDT.
    let (sdt_virt, entry_size) = if revision >= 2 && xsdt_addr != 0 {
        (
            if xsdt_addr < hhdm {
                xsdt_addr + hhdm
            } else {
                xsdt_addr
            },
            8usize,
        )
    } else {
        (
            if rsdt_addr < hhdm {
                rsdt_addr + hhdm
            } else {
                rsdt_addr
            },
            4usize,
        )
    };

    // SDT header: signature [u8;4] at 0, length u32 at 4.
    let sdt_len = read_u32(sdt_virt + 4) as u64;
    if sdt_len < 36 {
        crate::serial_println!("[acpi] sdt len={} too small", sdt_len);
        return;
    }
    let count = ((sdt_len - 36) / entry_size as u64) as usize;
    if count > 64 {
        crate::serial_println!("[acpi] sdt count={} too large", count);
        return;
    }

    for i in 0..count {
        let entry_off = 36 + i * entry_size;
        let table_phys = if entry_size == 8 {
            read_u64(sdt_virt + entry_off as u64)
        } else {
            read_u32(sdt_virt + entry_off as u64) as u64
        };
        let table_virt = if table_phys < hhdm {
            table_phys + hhdm
        } else {
            table_phys
        };
        let sig = sanitize_sig([
            read_u8(table_virt),
            read_u8(table_virt + 1),
            read_u8(table_virt + 2),
            read_u8(table_virt + 3),
        ]);
        let sig_str = core::str::from_utf8(&sig).unwrap_or("????");
        let len = read_u32(table_virt + 4);
        crate::serial_println!("[acpi] table {} at 0x{:x} len={}", sig_str, table_phys, len);
    }
}
