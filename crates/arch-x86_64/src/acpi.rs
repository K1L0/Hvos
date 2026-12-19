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

/// Maximum number of logical CPUs enumerated from ACPI MADT.
pub const MAX_CPUS: usize = 32;

/// CPU topology parsed from the ACPI MADT (`APIC` table).
#[derive(Clone, Copy, Debug)]
pub struct CpuTopology {
    pub lapic_phys: u64,
    pub apic_ids: [u8; MAX_CPUS],
    pub count: usize,
}

/// Summary of platform hardware tables discovered from ACPI (card 35.1).
#[derive(Clone, Copy, Debug, Default)]
pub struct AcpiHwInfo {
    pub rsdp_phys: u64,
    pub rsdp_rev: u8,
    pub lapic_phys: u64,
    pub ioapic_phys: u64,
    pub ioapic_gsi_base: u32,
    pub hpet_phys: u64,
    pub mcfg_base: u64,
    pub mcfg_start_bus: u8,
    pub mcfg_end_bus: u8,
    pub lapic_count: u16,
    pub ioapic_count: u16,
    pub mcfg_count: u16,
    pub s5: hv_abi::acpi_s5::AcpiS5Info,
}

static CACHED_S5: spin::Mutex<hv_abi::acpi_s5::AcpiS5Info> =
    spin::Mutex::new(hv_abi::acpi_s5::AcpiS5Info {
        pm1a_cnt_blk: 0,
        pm1b_cnt_blk: 0,
        smi_cmd: 0,
        acpi_enable: 0,
        slp_typa: 0,
        slp_typb: 0,
        valid: false,
    });

/// Return the ACPI `S5` soft-off parameters discovered from FADT + DSDT/SSDT at boot.
pub fn s5_info() -> hv_abi::acpi_s5::AcpiS5Info {
    *CACHED_S5.lock()
}

/// Scan an ACPI DSDT or SSDT table at `table_phys` for `\_S5_` sleep-type values.
///
/// # Safety
///
/// `hhdm` must map the ACPI table at `table_phys`.
unsafe fn scan_aml_table_for_s5(
    table_phys: u64,
    expected_sig: &[u8; 4],
    hhdm: u64,
) -> Option<(u8, u8)> {
    if table_phys == 0 {
        return None;
    }
    let va = if table_phys < hhdm {
        table_phys + hhdm
    } else {
        table_phys
    };
    let sig = [
        read_u8(va),
        read_u8(va + 1),
        read_u8(va + 2),
        read_u8(va + 3),
    ];
    if &sig != expected_sig {
        return None;
    }
    let total_len = read_u32(va + 4) as usize;
    if total_len <= 36 || total_len > 2 * 1024 * 1024 {
        return None;
    }
    let aml_len = total_len - 36;
    // SAFETY: caller guarantees the ACPI table at `table_phys` is mapped via `hhdm`,
    // and its SDT header length `total_len` is bounded to `<= 2 MiB`.
    let aml = unsafe { core::slice::from_raw_parts((va + 36) as *const u8, aml_len) };
    hv_abi::acpi_s5::parse_s5_from_aml(aml)
}

/// Scan the legacy BIOS ROM area (`0xE0000..0x100000`, 16-byte aligned) for an ACPI RSDP
/// (`"RSD PTR "` with a valid 20-byte checksum). Used as a fallback when no UEFI/bootloader RSDP
/// address was supplied.
///
/// # Safety
///
/// `hhdm` must map low physical memory `0xE0000..0x100000`.
pub unsafe fn find_rsdp_bios_ebda(hhdm: u64) -> Option<u64> {
    let mut phys = 0x000E_0000u64;
    while phys < 0x0010_0000 {
        let va = hhdm + phys;
        let sig = [
            read_u8(va),
            read_u8(va + 1),
            read_u8(va + 2),
            read_u8(va + 3),
            read_u8(va + 4),
            read_u8(va + 5),
            read_u8(va + 6),
            read_u8(va + 7),
        ];
        if sig == *b"RSD PTR " {
            let mut sum = 0u8;
            for i in 0..20u64 {
                sum = sum.wrapping_add(read_u8(va + i));
            }
            if sum == 0 {
                return Some(phys);
            }
        }
        phys += 16;
    }
    None
}

/// Discover ACPI 2.0 `XSDP` / 1.0 `RSDP`, `MADT` (`APIC` LAPIC + IOAPIC), `MCFG` (PCIe ECAM),
/// and `HPET` MMIO base addresses. Falls back to BIOS EBDA scan when `rsdp_addr` is `None`.
///
/// # Safety
///
/// `rsdp_addr` (if `Some`) must be a valid RSDP physical or HHDM-virtual address, and `hhdm` must
/// cover the ACPI tables.
pub unsafe fn discover_hw(rsdp_addr: Option<u64>, hhdm: u64) -> AcpiHwInfo {
    let mut info = AcpiHwInfo::default();
    let Some(raw_rsdp) = rsdp_addr.or_else(|| {
        // SAFETY: caller guarantees HHDM covers low BIOS memory.
        unsafe { find_rsdp_bios_ebda(hhdm) }
    }) else {
        return info;
    };

    let rsdp_virt = if raw_rsdp < hhdm {
        raw_rsdp + hhdm
    } else {
        raw_rsdp
    };
    let rsdp_phys = if raw_rsdp >= hhdm {
        raw_rsdp - hhdm
    } else {
        raw_rsdp
    };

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
        return info;
    }
    let revision = read_u8(rsdp_virt + 15);
    info.rsdp_phys = rsdp_phys;
    info.rsdp_rev = revision;

    let rsdt_addr = read_u32(rsdp_virt + 16) as u64;
    let xsdt_addr = read_u64(rsdp_virt + 24);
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

    let sdt_len = read_u32(sdt_virt + 4) as u64;
    if sdt_len < 36 {
        return info;
    }
    let count = ((sdt_len - 36) / entry_size as u64) as usize;
    if count > 64 {
        return info;
    }

    let mut fadt_fields: Option<hv_abi::acpi_s5::FadtPowerFields> = None;
    let mut ssdt_addrs = [0u64; 16];
    let mut ssdt_count = 0usize;

    for i in 0..count {
        let entry_off = 36 + i * entry_size;
        let table_phys = if entry_size == 8 {
            read_u64(sdt_virt + entry_off as u64)
        } else {
            read_u32(sdt_virt + entry_off as u64) as u64
        };
        if table_phys == 0 {
            continue;
        }
        let table_virt = if table_phys < hhdm {
            table_phys + hhdm
        } else {
            table_phys
        };
        let tsig = [
            read_u8(table_virt),
            read_u8(table_virt + 1),
            read_u8(table_virt + 2),
            read_u8(table_virt + 3),
        ];
        let total_len = read_u32(table_virt + 4) as usize;

        if tsig == *b"APIC" && total_len >= 44 {
            info.lapic_phys = read_u32(table_virt + 36) as u64;
            let mut off = 44usize;
            while off + 2 <= total_len {
                let entry_type = read_u8(table_virt + off as u64);
                let entry_len = read_u8(table_virt + off as u64 + 1) as usize;
                if entry_len < 2 || off + entry_len > total_len {
                    break;
                }
                if entry_type == 0 && entry_len >= 8 {
                    let flags = read_u32(table_virt + off as u64 + 4);
                    if (flags & 0x3) != 0 {
                        info.lapic_count = info.lapic_count.saturating_add(1);
                    }
                } else if entry_type == 1 && entry_len >= 12 {
                    let addr = read_u32(table_virt + off as u64 + 4) as u64;
                    let gsi_base = read_u32(table_virt + off as u64 + 8);
                    if info.ioapic_count == 0 {
                        info.ioapic_phys = addr;
                        info.ioapic_gsi_base = gsi_base;
                    }
                    info.ioapic_count = info.ioapic_count.saturating_add(1);
                }
                off += entry_len;
            }
        } else if tsig == *b"MCFG" && total_len >= 60 {
            // MCFG header is 44 bytes (36-byte SDT + 8-byte reserved), followed by 16-byte entries:
            // +0: base_addr (u64), +8: segment_group (u16), +10: start_bus (u8), +11: end_bus (u8).
            let mut off = 44usize;
            while off + 16 <= total_len {
                let base = read_u64(table_virt + off as u64);
                let start_bus = read_u8(table_virt + off as u64 + 10);
                let end_bus = read_u8(table_virt + off as u64 + 11);
                if info.mcfg_count == 0 && base != 0 {
                    info.mcfg_base = base;
                    info.mcfg_start_bus = start_bus;
                    info.mcfg_end_bus = end_bus;
                }
                info.mcfg_count = info.mcfg_count.saturating_add(1);
                off += 16;
            }
        } else if tsig == *b"HPET" && total_len >= 52 {
            // HPET ACPI table: 36-byte SDT, +36: event_timer_block_id (u32),
            // +40: Generic Address Structure (12 bytes; address u64 at +44).
            let addr = read_u64(table_virt + 44);
            if addr != 0 {
                info.hpet_phys = addr;
            }
        } else if tsig == *b"FACP" && total_len >= 72 {
            let copy_len = total_len.min(276);
            let mut fadt_buf = [0u8; 276];
            for (j, slot) in fadt_buf[..copy_len].iter_mut().enumerate() {
                *slot = read_u8(table_virt + j as u64);
            }
            if let Some(parsed) = hv_abi::acpi_s5::parse_fadt(&fadt_buf[..copy_len]) {
                fadt_fields = Some(parsed);
            }
        } else if tsig == *b"SSDT" && total_len > 36 && ssdt_count < ssdt_addrs.len() {
            ssdt_addrs[ssdt_count] = table_phys;
            ssdt_count += 1;
        }
    }

    if let Some(fadt) = fadt_fields {
        // SAFETY: `hhdm` covers ACPI tables referenced by FADT/XSDT.
        let mut s5_pair = unsafe { scan_aml_table_for_s5(fadt.dsdt_phys, b"DSDT", hhdm) };
        if s5_pair.is_none() {
            for &ssdt_phys in &ssdt_addrs[..ssdt_count] {
                // SAFETY: `hhdm` covers SSDT tables listed in RSDT/XSDT.
                if let Some(pair) = unsafe { scan_aml_table_for_s5(ssdt_phys, b"SSDT", hhdm) } {
                    s5_pair = Some(pair);
                    break;
                }
            }
        }
        let (slp_typa, slp_typb, has_s5) = match s5_pair {
            Some((a, b)) => (a, b, true),
            None => (0, 0, false),
        };
        info.s5 = hv_abi::acpi_s5::AcpiS5Info {
            pm1a_cnt_blk: fadt.pm1a_cnt_blk,
            pm1b_cnt_blk: fadt.pm1b_cnt_blk,
            smi_cmd: fadt.smi_cmd,
            acpi_enable: fadt.acpi_enable,
            slp_typa,
            slp_typb,
            valid: has_s5 && fadt.pm1a_cnt_blk != 0,
        };
        *CACHED_S5.lock() = info.s5;
        crate::serial_println!(
            "[acpi] s5: valid={} pm1a={:#x} pm1b={:#x} smi={:#x} en={:#x} slp_a={} slp_b={}",
            u8::from(info.s5.valid),
            info.s5.pm1a_cnt_blk,
            info.s5.pm1b_cnt_blk,
            info.s5.smi_cmd,
            info.s5.acpi_enable,
            info.s5.slp_typa,
            info.s5.slp_typb,
        );
    }

    crate::serial_println!(
        "[acpi] hw: rsdp={:#x} rev={} lapics={} ioapics={} ioapic={:#x} hpet={:#x} mcfg={:#x} buses={}..={}",
        info.rsdp_phys,
        info.rsdp_rev,
        info.lapic_count,
        info.ioapic_count,
        info.ioapic_phys,
        info.hpet_phys,
        info.mcfg_base,
        info.mcfg_start_bus,
        info.mcfg_end_bus,
    );
    info
}

/// Parse the ACPI MADT (`APIC`) table reachable from `rsdp_addr` to enumerate all enabled
/// (or online-capable) Processor Local APIC IDs (MADT Type 0 records).
///
/// # Safety
///
/// `rsdp_addr` must be a valid RSDP address (physical or HHDM-virtual), and `hhdm` must be the
/// HHDM offset covering the ACPI tables.
pub unsafe fn parse_madt(rsdp_addr: u64, hhdm: u64) -> Option<CpuTopology> {
    let rsdp_virt = if rsdp_addr < hhdm {
        rsdp_addr + hhdm
    } else {
        rsdp_addr
    };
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
        return None;
    }
    let revision = read_u8(rsdp_virt + 15);
    let rsdt_addr = read_u32(rsdp_virt + 16) as u64;
    let xsdt_addr = read_u64(rsdp_virt + 24);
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
    let sdt_len = read_u32(sdt_virt + 4) as u64;
    if sdt_len < 36 {
        return None;
    }
    let count = ((sdt_len - 36) / entry_size as u64) as usize;
    if count > 64 {
        return None;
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
        let tsig = [
            read_u8(table_virt),
            read_u8(table_virt + 1),
            read_u8(table_virt + 2),
            read_u8(table_virt + 3),
        ];
        if tsig != *b"APIC" {
            continue;
        }
        let total_len = read_u32(table_virt + 4) as usize;
        if total_len < 44 {
            return None;
        }
        let lapic_phys = read_u32(table_virt + 36) as u64;
        let mut topo = CpuTopology {
            lapic_phys,
            apic_ids: [0; MAX_CPUS],
            count: 0,
        };
        let mut off = 44usize;
        while off + 2 <= total_len {
            let entry_type = read_u8(table_virt + off as u64);
            let entry_len = read_u8(table_virt + off as u64 + 1) as usize;
            if entry_len < 2 || off + entry_len > total_len {
                break;
            }
            if entry_type == 0 && entry_len >= 8 {
                let apic_id = read_u8(table_virt + off as u64 + 3);
                let flags = read_u32(table_virt + off as u64 + 4);
                // Bit 0: Processor Enabled; Bit 1: Online Capable (ACPI 6.3+).
                if (flags & 0x3) != 0
                    && topo.count < MAX_CPUS
                    && !topo.apic_ids[..topo.count].contains(&apic_id)
                {
                    topo.apic_ids[topo.count] = apic_id;
                    topo.count += 1;
                }
            }
            off += entry_len;
        }
        return Some(topo);
    }
    None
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
