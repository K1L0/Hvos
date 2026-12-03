use ioapic::Ioapic;

const IOREGSEL: u32 = 0x00;
const IOWIN: u32 = 0x10;
const REDIR_FIRST_REG: u32 = 0x10;
const MASK_BIT: u32 = 1 << 16;

fn program(ap: &mut Ioapic, gsi: u8, vector: u8, masked: bool) {
    let reg = REDIR_FIRST_REG + 2 * gsi as u32;
    let low = vector as u32 | if masked { MASK_BIT } else { 0 };
    ap.mmio_write(IOREGSEL, reg);
    ap.mmio_write(IOWIN, low);
}

fn read_low(ap: &mut Ioapic, gsi: u8) -> u32 {
    let reg = REDIR_FIRST_REG + 2 * gsi as u32;
    ap.mmio_write(IOREGSEL, reg);
    ap.mmio_read(IOWIN)
}

#[test]
fn unmasked_gsi_routes_to_its_programmed_vector() {
    let mut ap = Ioapic::new();
    program(&mut ap, 10, 0x39, false);
    assert_eq!(ap.route_gsi(10), Some(0x39));
}

#[test]
fn masked_gsi_does_not_route() {
    let mut ap = Ioapic::new();
    program(&mut ap, 10, 0x39, true);
    assert_eq!(ap.route_gsi(10), None);
}

#[test]
fn masking_after_unmasking_deasserts_the_route() {
    let mut ap = Ioapic::new();
    program(&mut ap, 11, 0x3A, false);
    assert_eq!(ap.route_gsi(11), Some(0x3A));
    program(&mut ap, 11, 0x3A, true); // same vector, now masked: simulates IRQ deassertion
    assert_eq!(ap.route_gsi(11), None);
    program(&mut ap, 11, 0x3A, false); // unmask again: simulates re-assertion
    assert_eq!(ap.route_gsi(11), Some(0x3A));
}

#[test]
fn virtio_candidate_gsis_are_independent() {
    // GSI 10 (virtio-blk candidate) and GSI 11 (virtio-console candidate) must not alias.
    let mut ap = Ioapic::new();
    program(&mut ap, 10, 0x39, false);
    program(&mut ap, 11, 0x3A, false);
    assert_eq!(ap.route_gsi(10), Some(0x39));
    assert_eq!(ap.route_gsi(11), Some(0x3A));
    program(&mut ap, 10, 0x39, true);
    assert_eq!(ap.route_gsi(10), None);
    assert_eq!(
        ap.route_gsi(11),
        Some(0x3A),
        "masking GSI 10 must not affect GSI 11"
    );
}

#[test]
fn high_dword_destination_field_does_not_affect_routing() {
    // Only the low byte (vector) and bit 16 (mask) of the 64-bit entry matter to route_gsi.
    let mut ap = Ioapic::new();
    program(&mut ap, 10, 0x39, false);
    let reg_hi = REDIR_FIRST_REG + 2 * 10 + 1;
    ap.mmio_write(IOREGSEL, reg_hi);
    ap.mmio_write(IOWIN, 0xAB00_0000); // arbitrary destination/reserved bits
    assert_eq!(ap.route_gsi(10), Some(0x39));
}

#[test]
fn out_of_range_gsi_never_routes() {
    let ap = Ioapic::new();
    assert_eq!(ap.route_gsi(24), None);
    assert_eq!(ap.route_gsi(255), None);
}

#[test]
fn ioregsel_write_is_masked_to_one_byte() {
    let mut ap = Ioapic::new();
    ap.mmio_write(IOREGSEL, 0x1234_5600 | (REDIR_FIRST_REG + 20));
    ap.mmio_write(IOWIN, 0x39);
    assert_eq!(ap.route_gsi(10), Some(0x39));
}

#[test]
fn vector_byte_is_isolated_from_the_rest_of_the_low_dword() {
    let mut ap = Ioapic::new();
    // Program a vector plus unrelated high bits of the low dword (delivery mode / trigger / polarity
    // bits this code does not yet interpret); route_gsi must still report only the vector byte.
    program(&mut ap, 12, 0x41, false);
    let current = read_low(&mut ap, 12);
    let reg = REDIR_FIRST_REG + 2 * 12;
    ap.mmio_write(IOREGSEL, reg);
    ap.mmio_write(IOWIN, current | 0x0000_7F00); // set bits 8..=14 (delivery mode / dest mode / polarity / trigger)
    assert_eq!(ap.route_gsi(12), Some(0x41));
}
