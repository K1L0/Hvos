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
pub const MADT_LEN: usize = 44 + 8 + 12 + 10 + 10 + 10;

pub const RSDP_OFF: usize = 0x000;
pub const XSDT_OFF: usize = 0x040;
pub const FADT_OFF: usize = 0x100;
pub const MADT_OFF: usize = 0x200;

pub const LAPIC_BASE: u32 = 0xFEE0_0000;
pub const IOAPIC_BASE: u32 = 0xFEC0_0000;
pub const PM_TMR_PORT: u32 = 0x608;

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

/// Fill `out` (zeroed first) with RSDP/XSDT/FADT/MADT laid out for guest base [`ACPI_BASE_GPA`].
pub fn build_tables(out: &mut [u8; ACPI_BLOB_BYTES]) {
    out.fill(0);

    // FADT (revision 3).
    let fadt_gpa = ACPI_BASE_GPA + FADT_OFF as u64;
    {
        let t = &mut out[FADT_OFF..FADT_OFF + FADT_LEN];
        sdt_header(t, b"FACP", 3);
        put_u16(t, 46, 9); // SCI_INT
        put_u32(t, 76, PM_TMR_PORT); // PM_TMR_BLK
        t[91] = 4; // PM_TMR_LEN
        put_u16(t, 109, 1); // IAPC_BOOT_ARCH: legacy devices present
        put_u32(t, 112, (1 << 0) | (1 << 2)); // WBINVD | PROC_C1
        fix_checksum(t, 9);
    }

    // MADT.
    let madt_gpa = ACPI_BASE_GPA + MADT_OFF as u64;
    {
        let t = &mut out[MADT_OFF..MADT_OFF + MADT_LEN];
        sdt_header(t, b"APIC", 3);
        put_u32(t, 36, LAPIC_BASE);
        put_u32(t, 40, 1); // PCAT_COMPAT
        let p = &mut t[44..];
        // Processor Local APIC.
        p[0] = 0;
        p[1] = 8;
        p[2] = 0; // ACPI processor ID
        p[3] = 0; // APIC ID
        put_u32(p, 4, 1); // enabled
                          // I/O APIC.
        let p = &mut p[8..];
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
                          // PCI INTx: virtio-blk (IRQ 10) and virtio-console (IRQ 11) wired 1:1 to GSI 10/11,
                          // active-low level-triggered.
        let mut p = &mut p[10..];
        for gsi in [10u8, 11] {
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
    }
}
