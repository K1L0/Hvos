//! Pure CMOS RTC register decoding (card 45.0).
//!
//! Shared by `dom0-rt` (which reads the host CMOS RTC ports `0x70`/`0x71` and formats the
//! `hvos_rtc=<unix_epoch>` kernel cmdline) and the host test suite. All logic is heap-free and
//! deterministic: the raw CMOS register bytes (`sec`, `min`, `hour`, `day`, `month`, `year`,
//! `century`, `reg_b` status register `0x0B`) are decoded here so BCD/binary and 12h/24h
//! conversion can be unit tested on the host.
#![allow(dead_code)]

/// Lowest year accepted as a plausible wall-clock reading (2026-01-01T00:00:00Z).
pub const MIN_EPOCH: u64 = 1_767_225_600;

/// Decodes `v` as binary-coded decimal (`0x23` -> `23`) when `bcd` is true, else binary.
fn decode(v: u8, bcd: bool) -> u8 {
    if bcd { (v >> 4) * 10 + (v & 0x0F) } else { v }
}

/// Converts a civil date (`year`, `month` 1..=12, `day` 1..=31) to days since 1970-01-01
/// (Howard Hinnant's days-from-civil algorithm). Returns `None` for out-of-range fields.
pub fn days_from_civil(year: u64, month: u8, day: u8) -> Option<u64> {
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - u64::from(month <= 2);
    let era = y / 400;
    let yoe = y - era * 400;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days)
}

/// Decodes the raw CMOS RTC register bytes into a UTC Unix timestamp.
///
/// `reg_b` is CMOS register `0x0B`:
/// - bit 2 (`0x04`): 1 = binary, 0 = BCD (always BCD on PC/QEMU);
/// - bit 1 (`0x02`): 1 = 24-hour mode, 0 = 12-hour mode (bit 7 of `hour` is the PM flag).
///
/// Returns `None` when the decoded fields are not a plausible calendar date (year < 1970,
/// month/day out of range, hour/min/sec >= 60, or the resulting epoch < [`MIN_EPOCH`]).
#[allow(clippy::too_many_arguments)]
pub fn decode_cmos_epoch(
    sec: u8,
    min: u8,
    hour: u8,
    day: u8,
    month: u8,
    year: u8,
    century: u8,
    reg_b: u8,
) -> Option<u64> {
    let bcd = reg_b & 0x04 == 0;
    let sec = decode(sec & 0x7F, bcd);
    let min = decode(min & 0x7F, bcd);
    let pm = hour & 0x80 != 0;
    let mut hour = decode(hour & 0x7F, bcd);
    if reg_b & 0x02 == 0 && pm {
        // 12-hour mode: 12 AM is 0, 12 PM is 12, 1..11 PM is 13..23.
        hour = (hour % 12) + 12;
    }
    let day = decode(day, bcd);
    let month = decode(month, bcd);
    let year = decode(year, bcd);
    let century = decode(century, bcd);
    if sec >= 60 || min >= 60 || hour >= 24 {
        return None;
    }
    let full_year = if century >= 19 {
        u64::from(century) * 100 + u64::from(year)
    } else {
        2000 + u64::from(year)
    };
    let days = days_from_civil(full_year, month, day)?;
    let epoch = days * 86_400 + u64::from(hour) * 3_600 + u64::from(min) * 60 + u64::from(sec);
    (epoch >= MIN_EPOCH).then_some(epoch)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-15T12:34:56Z = 1797338096
    const EXPECTED: u64 = 1_797_338_096;

    #[test]
    fn decodes_bcd_24h() {
        // Fields: sec=0x56, min=0x34, hour=0x12, day=0x15, month=0x12, year=0x26, century=0x20.
        let e = decode_cmos_epoch(0x56, 0x34, 0x12, 0x15, 0x12, 0x26, 0x20, 0x02).unwrap();
        assert_eq!(e, EXPECTED);
    }

    #[test]
    fn decodes_binary_24h() {
        let reg_b = 0x02 | 0x04; // 24h + binary
        let e = decode_cmos_epoch(56, 34, 12, 15, 12, 26, 20, reg_b).unwrap();
        assert_eq!(e, EXPECTED);
    }

    #[test]
    fn decodes_bcd_12h_pm_and_am() {
        // 12-hour mode (bit 1 clear), BCD. 12:34:56 PM has the PM bit (0x80) set on the hour.
        let reg_b = 0x00; // 12h mode, BCD
        let e = decode_cmos_epoch(0x56, 0x34, 0x92, 0x15, 0x12, 0x26, 0x20, reg_b).unwrap();
        assert_eq!(e, EXPECTED);
        // 01:34:56 AM (no PM bit) -> 01:34:56Z on 2026-12-15.
        let am = decode_cmos_epoch(0x56, 0x34, 0x01, 0x15, 0x12, 0x26, 0x20, reg_b).unwrap();
        assert_eq!(am, 1_797_298_496);
        // 11:34:56 AM (no PM bit) -> 11:34:56Z.
        let am11 = decode_cmos_epoch(0x56, 0x34, 0x11, 0x15, 0x12, 0x26, 0x20, reg_b).unwrap();
        assert_eq!(am11, EXPECTED - 3600);
        // 01:34:56 PM (PM bit set on 01) -> 13:34:56Z.
        let pm1 = decode_cmos_epoch(0x56, 0x34, 0x81, 0x15, 0x12, 0x26, 0x20, reg_b).unwrap();
        assert_eq!(pm1, EXPECTED + 3600);
    }

    #[test]
    fn rejects_pre_2026_and_invalid_fields() {
        // 2025-12-31T23:59:59Z is below the 2026 floor.
        assert!(decode_cmos_epoch(0x59, 0x59, 0x23, 0x31, 0x12, 0x25, 0x20, 0x02).is_none());
        // Invalid month/day/hour/sec.
        assert!(decode_cmos_epoch(0, 0, 0, 15, 0x13, 0x26, 0x20, 0x02).is_none());
        assert!(decode_cmos_epoch(0, 0, 0, 0, 0x12, 0x26, 0x20, 0x02).is_none());
        assert!(decode_cmos_epoch(60, 0, 0, 15, 0x12, 0x26, 0x20, 0x06).is_none());
        assert!(decode_cmos_epoch(0, 0, 24, 15, 0x12, 0x26, 0x20, 0x06).is_none());
    }

    #[test]
    fn epoch_2026_01_01_exact() {
        // 2026-01-01T01:00:00Z == MIN_EPOCH (00:00:00Z is below the strict 2026 floor).
        let e = decode_cmos_epoch(0, 0, 0x00, 0x01, 0x01, 0x26, 20, 0x02).unwrap();
        assert_eq!(e, MIN_EPOCH);
    }

    #[test]
    fn century_fallback_without_century_register() {
        // QEMU can leave CMOS 0x32 (century) at 0: fall back to 2000 + year.
        let e = decode_cmos_epoch(0x56, 0x34, 0x12, 0x15, 0x12, 0x26, 0x00, 0x02).unwrap();
        assert_eq!(e, EXPECTED);
    }
}
