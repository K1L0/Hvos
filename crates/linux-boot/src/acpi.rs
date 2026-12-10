//! Minimal guest ACPI 2.0+ tables (`RSDP`, `XSDT`, `FADT`, `MADT`) placed at [`ACPI_BASE_GPA`].

/// Guest physical base of the table blob (also the value of `BootParams.acpi_rsdp_addr`).
pub const ACPI_BASE_GPA: u64 = 0x000E_0000;
/// Size of the E820 `ACPI Reclaimable` window.
pub const ACPI_REGION_BYTES: u64 = 0x1_0000;
/// Bytes actually written by [`build_tables`].
pub const ACPI_BLOB_BYTES: usize = 0x1000;

pub const RSDP_LEN: usize = 36;
pub const HEADER_LEN: usize = 36;
pub const XSDT_LEN: usize = HEADER_LEN + 2 * 8;
pub const FADT_LEN: usize = 244;
pub const MADT_LEN: usize = 44 + 8 + 12 + 10 + 10 + 10 + 10 + 10 + 10 + 10;
/// Maximum guest vCPUs supported by the dynamic ACPI MADT builder (card 31.0).
pub const MAX_ACPI_VCPUS: u32 = 4;

/// Byte length of the guest MADT for `nr_vcpus` (`1..=MAX_ACPI_VCPUS`) Processor Local APIC entries.
pub const fn madt_len(nr_vcpus: u32) -> usize {
    let n = if nr_vcpus < 1 {
        1
    } else if nr_vcpus > MAX_ACPI_VCPUS {
        MAX_ACPI_VCPUS
    } else {
        nr_vcpus
    } as usize;
    44 + n * 8 + 12 + 7 * 10
}

pub const RSDP_OFF: usize = 0x000;
pub const XSDT_OFF: usize = 0x040;
pub const FADT_OFF: usize = 0x100;
pub const MADT_OFF: usize = 0x200;
pub const DSDT_OFF: usize = 0x300;
/// AML body of the DSDT: `Scope(\_SB) { Device(PCI0) { _HID = PNP0A03, _UID = 0, _BBN = 0,
/// _PRT = {slot 1 INTA -> GSI 11 (virtio-console), slot 2 INTA -> GSI 10 (virtio-blk),
/// slot 3 INTA -> GSI 12 (virtio-vsock), slot 4 INTA -> GSI 13 (virtio-gpu),
/// slot 5 INTA -> GSI 14 (virtio-input), slot 6 INTA -> GSI 15 (virtio-net)} } }`.
/// A DSDT is required (without one ACPICA indexes `tables[-1]` in `acpi_tb_load_namespace` once
/// PCI is built in and oopses) and the PCI0 root device makes Linux scan bus 0 through the
/// 0xCF8/0xCFC window and route INTx from the Interrupt Line register.
const DSDT_AML: [u8; 118] = [
    0x10, 0x45, 0x07, 0x5C, 0x5F, 0x53, 0x42, 0x5F, // Scope(\\_SB_), 2-byte PkgLength = 117
    0x5B, 0x82, 0x4C, 0x06, b'P', b'C', b'I', b'0', // Device(PCI0), 2-byte PkgLength = 108
    0x08, b'_', b'H', b'I', b'D', 0x0C, 0x41, 0xD0, 0x0A,
    0x03, // Name(_HID, EisaId("PNP0A03"))
    0x08, b'_', b'U', b'I', b'D', 0x00, // Name(_UID, 0)
    0x08, b'_', b'B', b'B', b'N', 0x00, // Name(_BBN, 0)
    // Name(_PRT, Package(4) { {0x0001FFFF, 0, 0, 11}, {0x0002FFFF, 0, 0, 10}, {0x0003FFFF, 0, 0, 12},
    //                        {0x0004FFFF, 0, 0, 13},
    //                        {0x0005FFFF, 0, 0, 14}, {0x0006FFFF, 0, 0, 15} })
    0x08, b'_', b'P', b'R', b'T', 0x12, 0x4A, 0x06, //
    0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x01, 0x00, 0x00, 0x00, 0x0A,
    0x0B, // slot 1 INTA -> GSI 11
    0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x02, 0x00, 0x00, 0x00, 0x0A,
    0x0A, // slot 2 INTA -> GSI 10
    0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x03, 0x00, 0x00, 0x00, 0x0A,
    0x0C, // slot 3 INTA -> GSI 12
    0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x04, 0x00, 0x00, 0x00, 0x0A,
    0x0D, // slot 4 INTA -> GSI 13
    0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x05, 0x00, 0x00, 0x00, 0x0A,
    0x0E, // slot 5 INTA -> GSI 14
    0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x06, 0x00, 0x00, 0x00, 0x0A,
    0x0F, // slot 6 INTA -> GSI 15
];
pub const DSDT_LEN: usize = HEADER_LEN + DSDT_AML.len();

pub const LAPIC_BASE: u32 = 0xFEE0_0000;
pub const IOAPIC_BASE: u32 = 0xFEC0_0000;
pub const PM_TMR_PORT: u32 = 0x608;
pub const PM1A_EVT_PORT: u32 = 0x600;
pub const PM1A_CNT_PORT: u32 = 0x604;

const OEM_ID: &[u8; 6] = b"HVOS  ";
const OEM_TABLE_ID: &[u8; 8] = b"HVOSVM  ";
const CREATOR_ID: &[u8; 4] = b"HVOS";

fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

/// Byte that makes the sum of `b` (with `b[at]` currently zero) equal 0 mod 256.
fn fix_checksum(b: &mut [u8], at: usize) {
    b[at] = 0;
    let sum = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
    b[at] = 0u8.wrapping_sub(sum);
}

/// Write a standard 36-byte SDT header; `t` is exactly the table's bytes.
fn sdt_header(t: &mut [u8], sig: &[u8; 4], rev: u8) {
    t[0..4].copy_from_slice(sig);
    put_u32(t, 4, t.len() as u32);
    t[8] = rev;
    t[10..16].copy_from_slice(OEM_ID);
    t[16..24].copy_from_slice(OEM_TABLE_ID);
    put_u32(t, 24, 1);
    t[28..32].copy_from_slice(CREATOR_ID);
    put_u32(t, 32, 1);
}

/// Fill `out` (zeroed first) with RSDP/XSDT/FADT/MADT laid out for guest base [`ACPI_BASE_GPA`]
/// with 1 Processor Local APIC entry.
pub fn build_tables(out: &mut [u8; ACPI_BLOB_BYTES]) {
    build_tables_for_vcpus(out, 1);
}

/// Fill `out` (zeroed first) with RSDP/XSDT/FADT/MADT laid out for guest base [`ACPI_BASE_GPA`],
/// emitting `nr_vcpus` (`1..=MAX_ACPI_VCPUS`) enabled Processor Local APIC entries (`type = 0`,
/// `acpi_id = 0..N-1`, `apic_id = 0..N-1`, `flags = 1`) in the MADT.
pub fn build_tables_for_vcpus(out: &mut [u8; ACPI_BLOB_BYTES], nr_vcpus: u32) {
    let vcpus = nr_vcpus.clamp(1, MAX_ACPI_VCPUS);
    out.fill(0);

    // FADT (revision 3).
    let fadt_gpa = ACPI_BASE_GPA + FADT_OFF as u64;
    {
        let t = &mut out[FADT_OFF..FADT_OFF + FADT_LEN];
        sdt_header(t, b"FACP", 3);
        put_u32(t, 40, (ACPI_BASE_GPA + DSDT_OFF as u64) as u32); // DSDT
        put_u64(t, 140, ACPI_BASE_GPA + DSDT_OFF as u64); // X_DSDT
        put_u16(t, 46, 9); // SCI_INT
                           // PM1a event/control blocks: required by ACPICA to start the interpreter, which the guest
                           // needs for PCI INTx (otherwise `can't find IRQ for PCI INT A`). The ports are unclaimed
                           // (read as ones, writes vanish): SCI_EN reads set, no fixed event is ever raised.
        put_u32(t, 56, PM1A_EVT_PORT);
        put_u32(t, 64, PM1A_CNT_PORT);
        put_u32(t, 76, PM_TMR_PORT); // PM_TMR_BLK
        t[88] = 4; // PM1_EVT_LEN
        t[89] = 2; // PM1_CNT_LEN
        t[91] = 4; // PM_TMR_LEN
        put_u16(t, 109, 1); // IAPC_BOOT_ARCH: legacy devices present
        put_u32(t, 112, (1 << 0) | (1 << 2)); // WBINVD | PROC_C1
        fix_checksum(t, 9);
    }

    // DSDT (empty AML).
    {
        let t = &mut out[DSDT_OFF..DSDT_OFF + DSDT_LEN];
        sdt_header(t, b"DSDT", 2);
        t[HEADER_LEN..].copy_from_slice(&DSDT_AML);
        fix_checksum(t, 9);
    }

    // MADT.
    let madt_gpa = ACPI_BASE_GPA + MADT_OFF as u64;
    let madt_bytes = madt_len(vcpus);
    {
        let t = &mut out[MADT_OFF..MADT_OFF + madt_bytes];
        sdt_header(t, b"APIC", 3);
        put_u32(t, 36, LAPIC_BASE);
        put_u32(t, 40, 1); // PCAT_COMPAT
        let mut p = &mut t[44..];
        // Processor Local APIC entries (vcpu 0..vcpus-1).
        for cpu_id in 0..vcpus {
            p[0] = 0;
            p[1] = 8;
            p[2] = cpu_id as u8; // ACPI processor ID
            p[3] = cpu_id as u8; // APIC ID
            put_u32(p, 4, 1); // enabled
            p = &mut p[8..];
        }
        // I/O APIC.
        p[0] = 1;
        p[1] = 12;
        p[2] = 0; // IOAPIC ID
        put_u32(p, 4, IOAPIC_BASE);
        put_u32(p, 8, 0); // GSI base
                          // Interrupt Source Override: ISA IRQ0 -> GSI 2.
        let p = &mut p[12..];
        p[0] = 2;
        p[1] = 10;
        p[2] = 0; // bus
        p[3] = 0; // source IRQ
        put_u32(p, 4, 2); // GSI
        put_u16(p, 8, 0); // flags
                          // PCI INTx: virtio-blk (IRQ 10), virtio-console (IRQ 11) and virtio-vsock (IRQ 12), virtio-gpu (IRQ 13), virtio-input (IRQ 14) and virtio-net (IRQ 15) wired 1:1 to GSI 10..15,
                          // active-low level-triggered.
        let mut p = &mut p[10..];
        for gsi in [10u8, 11, 12, 13, 14, 15] {
            p[0] = 2;
            p[1] = 10;
            p[2] = 0; // bus
            p[3] = gsi; // source IRQ
            put_u32(p, 4, gsi as u32); // GSI
            put_u16(p, 8, 0x000F); // active low, level triggered
            p = &mut p[10..];
        }
        fix_checksum(t, 9);
    }

    // XSDT -> FADT, MADT.
    let xsdt_gpa = ACPI_BASE_GPA + XSDT_OFF as u64;
    {
        let t = &mut out[XSDT_OFF..XSDT_OFF + XSDT_LEN];
        sdt_header(t, b"XSDT", 1);
        put_u64(t, 36, fadt_gpa);
        put_u64(t, 44, madt_gpa);
        fix_checksum(t, 9);
    }

    // RSDP (ACPI 2.0): checksum covers the first 20 bytes, ext checksum all 36.
    {
        let t = &mut out[RSDP_OFF..RSDP_OFF + RSDP_LEN];
        t[0..8].copy_from_slice(b"RSD PTR ");
        t[9..15].copy_from_slice(OEM_ID);
        t[15] = 2; // revision
        put_u32(t, 20, RSDP_LEN as u32);
        put_u64(t, 24, xsdt_gpa);
        fix_checksum(&mut t[..20], 8);
        fix_checksum(t, 32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(b: &[u8]) -> u8 {
        b.iter().fold(0u8, |a, &x| a.wrapping_add(x))
    }
    fn u32_at(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
    }
    fn u64_at(b: &[u8], o: usize) -> u64 {
        u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
    }

    fn blob() -> [u8; ACPI_BLOB_BYTES] {
        let mut b = [0u8; ACPI_BLOB_BYTES];
        build_tables(&mut b);
        b
    }

    #[test]
    fn rsdp_valid() {
        let b = blob();
        let r = &b[RSDP_OFF..RSDP_OFF + RSDP_LEN];
        assert_eq!(&r[0..8], b"RSD PTR ");
        assert_eq!(r[15], 2);
        assert_eq!(u32_at(r, 20), 36);
        assert_eq!(sum(&r[..20]), 0);
        assert_eq!(sum(r), 0);
        assert_eq!(u64_at(r, 24), ACPI_BASE_GPA + XSDT_OFF as u64);
    }

    #[test]
    fn xsdt_points_at_fadt_and_madt() {
        let b = blob();
        let t = &b[XSDT_OFF..XSDT_OFF + XSDT_LEN];
        assert_eq!(&t[0..4], b"XSDT");
        assert_eq!(u32_at(t, 4) as usize, XSDT_LEN);
        assert_eq!(sum(t), 0);
        assert_eq!(u64_at(t, 36), ACPI_BASE_GPA + FADT_OFF as u64);
        assert_eq!(u64_at(t, 44), ACPI_BASE_GPA + MADT_OFF as u64);
        let f = u64_at(t, 36) - ACPI_BASE_GPA;
        let m = u64_at(t, 44) - ACPI_BASE_GPA;
        assert_eq!(&b[f as usize..f as usize + 4], b"FACP");
        assert_eq!(&b[m as usize..m as usize + 4], b"APIC");
    }

    #[test]
    fn dsdt_referenced_by_fadt() {
        let b = blob();
        let d = &b[DSDT_OFF..DSDT_OFF + DSDT_LEN];
        assert_eq!(&d[0..4], b"DSDT");
        assert_eq!(u32_at(d, 4) as usize, DSDT_LEN);
        assert_eq!(sum(d), 0);
        // PkgLengths in the AML must match the real sizes.
        let aml = &d[HEADER_LEN..];
        assert_eq!(aml.len(), 118);
        assert_eq!(aml[0], 0x10);
        assert_eq!(
            ((aml[1] & 0xF) as usize) | (aml[2] as usize) << 4,
            aml.len() - 1
        );
        let f = &b[FADT_OFF..FADT_OFF + FADT_LEN];
        assert_eq!(u32_at(f, 40) as u64, ACPI_BASE_GPA + DSDT_OFF as u64);
        assert_eq!(u64_at(f, 140), ACPI_BASE_GPA + DSDT_OFF as u64);
    }

    #[test]
    fn fadt_valid() {
        let b = blob();
        let t = &b[FADT_OFF..FADT_OFF + FADT_LEN];
        assert_eq!(&t[0..4], b"FACP");
        assert_eq!(u32_at(t, 4) as usize, FADT_LEN);
        assert_eq!(t[8], 3);
        assert_eq!(sum(t), 0);
        assert_eq!(u32_at(t, 76), PM_TMR_PORT);
        assert_eq!(t[91], 4);
        assert_ne!(u32_at(t, 112), 0);
    }

    #[test]
    fn madt_valid() {
        let b = blob();
        let t = &b[MADT_OFF..MADT_OFF + MADT_LEN];
        assert_eq!(&t[0..4], b"APIC");
        assert_eq!(u32_at(t, 4) as usize, MADT_LEN);
        assert_eq!(sum(t), 0);
        assert_eq!(u32_at(t, 36), 0xFEE0_0000);
        assert_eq!(u32_at(t, 40), 1);
        assert_eq!(&t[44..52], &[0, 8, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&t[52..56], &[1, 12, 0, 0]);
        assert_eq!(u32_at(t, 56), 0xFEC0_0000);
        assert_eq!(u32_at(t, 60), 0);
        assert_eq!(&t[64..70], &[2, 10, 0, 0, 2, 0]);
        assert_eq!(u32_at(t, 68), 2);
        assert_eq!(&t[72..74], &[0, 0]);
        assert_eq!(&t[74..80], &[2, 10, 0, 10, 10, 0]);
        assert_eq!(&t[80..84], &[0, 0, 0x0F, 0]);
        assert_eq!(&t[84..90], &[2, 10, 0, 11, 11, 0]);
        assert_eq!(&t[90..94], &[0, 0, 0x0F, 0]);
        assert_eq!(&t[94..100], &[2, 10, 0, 12, 12, 0]);
        assert_eq!(&t[100..104], &[0, 0, 0x0F, 0]);
        assert_eq!(&t[104..110], &[2, 10, 0, 13, 13, 0]);
        assert_eq!(&t[110..114], &[0, 0, 0x0F, 0]);
        assert_eq!(&t[114..120], &[2, 10, 0, 14, 14, 0]);
        assert_eq!(&t[120..124], &[0, 0, 0x0F, 0]);
        assert_eq!(&t[124..130], &[2, 10, 0, 15, 15, 0]);
        assert_eq!(&t[130..134], &[0, 0, 0x0F, 0]);
    }

    #[test]
    fn madt_multi_vcpu_valid() {
        for n in [2u32, 4u32] {
            let mut b = [0u8; ACPI_BLOB_BYTES];
            build_tables_for_vcpus(&mut b, n);
            let len = madt_len(n);
            assert!(MADT_OFF + len <= DSDT_OFF);
            let t = &b[MADT_OFF..MADT_OFF + len];
            assert_eq!(&t[0..4], b"APIC");
            assert_eq!(u32_at(t, 4) as usize, len);
            assert_eq!(sum(t), 0);
            for i in 0..n as usize {
                let off = 44 + i * 8;
                assert_eq!(&t[off..off + 8], &[0, 8, i as u8, i as u8, 1, 0, 0, 0]);
            }
            let ioapic_off = 44 + (n as usize) * 8;
            assert_eq!(&t[ioapic_off..ioapic_off + 4], &[1, 12, 0, 0]);
            assert_eq!(u32_at(t, ioapic_off + 4), IOAPIC_BASE);
        }
    }
}
