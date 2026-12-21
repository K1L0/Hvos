//! virtio-gpu control-queue protocol (the part 15.0 needs: `GET_DISPLAY_INFO`).

pub const CMD_GET_DISPLAY_INFO: u32 = 0x0100;
pub const RESP_OK_NODATA: u32 = 0x1100;
pub const RESP_OK_DISPLAY_INFO: u32 = 0x1101;
pub const RESP_ERR_UNSPEC: u32 = 0x1200;

/// `VIRTIO_GPU_FLAG_FENCE`: the reply must echo `fence_id`.
pub const FLAG_FENCE: u32 = 1;

/// `struct virtio_gpu_ctrl_hdr`: type, flags, fence_id, ctx_id, ring_idx, padding.
pub const HDR_LEN: usize = 24;
pub const MAX_SCANOUTS: usize = 16;
/// One `struct virtio_gpu_display_one`: rect (4 x u32), enabled, flags.
const DISPLAY_ONE_LEN: usize = 24;
pub const DISPLAY_INFO_LEN: usize = HDR_LEN + MAX_SCANOUTS * DISPLAY_ONE_LEN;

/// The single scanout the device reports (the host Limine framebuffer size).
pub const DISPLAY_WIDTH: u32 = 1280;
pub const DISPLAY_HEIGHT: u32 = 800;
pub const NUM_SCANOUTS: u32 = 1;

/// Bounds for a configured scanout size (card 23.0; raised for bare-metal 1440p/4K/ultrawide/8K
/// GOP displays); both dimensions must be multiples of 4.
pub const MODE_W_MIN: u32 = 320;
pub const MODE_W_MAX: u32 = 7680;
pub const MODE_H_MIN: u32 = 240;
pub const MODE_H_MAX: u32 = 4320;

/// True when `(w, h)` is an acceptable advertised scanout size.
pub fn mode_is_valid(w: u32, h: u32) -> bool {
    (MODE_W_MIN..=MODE_W_MAX).contains(&w)
        && (MODE_H_MIN..=MODE_H_MAX).contains(&h)
        && w % 4 == 0
        && h % 4 == 0
}

/// Clamp and 4-align a requested `(w, h)` scanout size into `[MODE_W_MIN..=MODE_W_MAX]` x
/// `[MODE_H_MIN..=MODE_H_MAX]` (preserving aspect ratio when scaling down oversized modes) so
/// `mode_is_valid` is always satisfied.
pub fn clamp_mode(w: u32, h: u32) -> (u32, u32) {
    let mut cw = w.max(MODE_W_MIN);
    let mut ch = h.max(MODE_H_MIN);
    if cw > MODE_W_MAX {
        ch = ((u64::from(ch) * u64::from(MODE_W_MAX)) / u64::from(cw)) as u32;
        cw = MODE_W_MAX;
    }
    if ch > MODE_H_MAX {
        cw = ((u64::from(cw) * u64::from(MODE_H_MAX)) / u64::from(ch)) as u32;
        ch = MODE_H_MAX;
    }
    let aw = (cw & !3).clamp(MODE_W_MIN, MODE_W_MAX);
    let ah = (ch & !3).clamp(MODE_H_MIN, MODE_H_MAX);
    (aw, ah)
}

/// Device-specific config (`struct virtio_gpu_config`, 16 bytes): events_read, events_clear,
/// num_scanouts, num_capsets. Byte `i` of it.
pub fn config_byte(i: u32) -> u8 {
    let words = [0u32, 0, NUM_SCANOUTS, 0];
    match words.get((i / 4) as usize) {
        Some(w) => (w >> (8 * (i % 4))) as u8,
        None => 0,
    }
}

pub(crate) fn put_hdr(out: &mut [u8], ty: u32, req: &[u8]) {
    out[..HDR_LEN].fill(0);
    out[0..4].copy_from_slice(&ty.to_le_bytes());
    let flags = u32::from_le_bytes([req[4], req[5], req[6], req[7]]);
    if flags & FLAG_FENCE != 0 {
        out[4..8].copy_from_slice(&FLAG_FENCE.to_le_bytes());
        out[8..16].copy_from_slice(&req[8..16]); // fence_id
        out[16..20].copy_from_slice(&req[16..20]); // ctx_id
    }
}

/// Build the reply to one control command. `req` is the device-readable part of the chain
/// (at least the header). Returns the number of bytes of `out` that make up the reply.
/// Everything except `GET_DISPLAY_INFO` answers `ERR_UNSPEC` for now.
pub fn handle_ctrl(req: &[u8], out: &mut [u8; DISPLAY_INFO_LEN]) -> usize {
    handle_ctrl_sized(req, out, DISPLAY_WIDTH, DISPLAY_HEIGHT)
}

/// Like [`handle_ctrl`], but `GET_DISPLAY_INFO` reports a `width` x `height` scanout.
pub fn handle_ctrl_sized(
    req: &[u8],
    out: &mut [u8; DISPLAY_INFO_LEN],
    width: u32,
    height: u32,
) -> usize {
    let mut hdr = [0u8; HDR_LEN];
    let n = req.len().min(HDR_LEN);
    hdr[..n].copy_from_slice(&req[..n]);
    let ty = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    if req.len() >= HDR_LEN && ty == CMD_GET_DISPLAY_INFO {
        out.fill(0);
        put_hdr(out, RESP_OK_DISPLAY_INFO, &hdr);
        let one = &mut out[HDR_LEN..HDR_LEN + DISPLAY_ONE_LEN];
        // rect x, y = 0; width, height; enabled = 1; flags = 0.
        one[8..12].copy_from_slice(&width.to_le_bytes());
        one[12..16].copy_from_slice(&height.to_le_bytes());
        one[16..20].copy_from_slice(&1u32.to_le_bytes());
        DISPLAY_INFO_LEN
    } else {
        put_hdr(out, RESP_ERR_UNSPEC, &hdr);
        HDR_LEN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hdr(ty: u32, flags: u32, fence: u64) -> [u8; HDR_LEN] {
        let mut h = [0u8; HDR_LEN];
        h[0..4].copy_from_slice(&ty.to_le_bytes());
        h[4..8].copy_from_slice(&flags.to_le_bytes());
        h[8..16].copy_from_slice(&fence.to_le_bytes());
        h
    }

    fn u32_at(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
    }

    #[test]
    fn display_info_reports_one_scanout() {
        let mut out = [0xAAu8; DISPLAY_INFO_LEN];
        let n = handle_ctrl(&hdr(CMD_GET_DISPLAY_INFO, 0, 0), &mut out);
        assert_eq!(n, 408);
        assert_eq!(u32_at(&out, 0), RESP_OK_DISPLAY_INFO);
        assert_eq!(u32_at(&out, 4), 0);
        assert_eq!(u32_at(&out, 24 + 8), 1280);
        assert_eq!(u32_at(&out, 24 + 12), 800);
        assert_eq!(u32_at(&out, 24 + 16), 1);
        // Scanout 1 is disabled.
        assert!(out[48..].iter().all(|&b| b == 0));
    }

    #[test]
    fn configured_mode_is_reported() {
        let mut out = [0xAAu8; DISPLAY_INFO_LEN];
        let n = handle_ctrl_sized(&hdr(CMD_GET_DISPLAY_INFO, 0, 0), &mut out, 600, 700);
        assert_eq!(n, DISPLAY_INFO_LEN);
        assert_eq!(u32_at(&out, 0), RESP_OK_DISPLAY_INFO);
        assert_eq!(u32_at(&out, 24 + 8), 600);
        assert_eq!(u32_at(&out, 24 + 12), 700);
        assert_eq!(u32_at(&out, 24 + 16), 1);
        assert!(out[48..].iter().all(|&b| b == 0));
        // The default entry point is the 1280x800 mode.
        let mut dflt = [0u8; DISPLAY_INFO_LEN];
        handle_ctrl(&hdr(CMD_GET_DISPLAY_INFO, 0, 0), &mut dflt);
        let mut same = [0u8; DISPLAY_INFO_LEN];
        handle_ctrl_sized(&hdr(CMD_GET_DISPLAY_INFO, 0, 0), &mut same, 1280, 800);
        assert_eq!(dflt, same);
    }

    #[test]
    fn mode_bounds() {
        assert!(mode_is_valid(1280, 800));
        assert!(mode_is_valid(600, 700));
        assert!(mode_is_valid(320, 240));
        assert!(mode_is_valid(1920, 1200));
        // Bare-metal 1440p, ultrawide, 4K, 5K ultrawide, and 8K tabbed scanouts.
        assert!(mode_is_valid(2544, 1392));
        assert!(mode_is_valid(3424, 1392));
        assert!(mode_is_valid(3824, 2112));
        assert!(mode_is_valid(5104, 1392));
        assert!(mode_is_valid(7680, 4320));
        assert!(!mode_is_valid(316, 700));
        assert!(!mode_is_valid(7684, 700));
        assert!(!mode_is_valid(600, 236));
        assert!(!mode_is_valid(600, 4324));
        assert!(!mode_is_valid(0, 0));
        assert!(!mode_is_valid(602, 700));
        assert!(!mode_is_valid(600, 702));
    }

    #[test]
    fn clamp_mode_always_valid() {
        for &(w, h) in &[
            (0, 0),
            (100, 100),
            (1264, 752),
            (2544, 1392),
            (3824, 2112),
            (5104, 1392),
            (9000, 5000),
            (1265, 753),
        ] {
            let (cw, ch) = clamp_mode(w, h);
            assert!(mode_is_valid(cw, ch), "clamp_mode({w},{h}) -> ({cw},{ch})");
        }
        assert_eq!(clamp_mode(2544, 1392), (2544, 1392));
        assert_eq!(clamp_mode(3824, 2112), (3824, 2112));
    }

    #[test]
    fn sized_errors_are_unchanged() {
        let mut out = [0u8; DISPLAY_INFO_LEN];
        assert_eq!(
            handle_ctrl_sized(&hdr(0x0101, 0, 0), &mut out, 600, 700),
            HDR_LEN
        );
        assert_eq!(u32_at(&out, 0), RESP_ERR_UNSPEC);
    }

    #[test]
    fn fence_is_echoed() {
        let mut out = [0u8; DISPLAY_INFO_LEN];
        handle_ctrl(
            &hdr(CMD_GET_DISPLAY_INFO, FLAG_FENCE, 0x1122_3344_5566),
            &mut out,
        );
        assert_eq!(u32_at(&out, 4), FLAG_FENCE);
        assert_eq!(&out[8..16], &0x1122_3344_5566u64.to_le_bytes());
    }

    #[test]
    fn unknown_and_short_commands_error() {
        let mut out = [0u8; DISPLAY_INFO_LEN];
        assert_eq!(handle_ctrl(&hdr(0x0101, 0, 0), &mut out), HDR_LEN);
        assert_eq!(u32_at(&out, 0), RESP_ERR_UNSPEC);
        assert_eq!(handle_ctrl(&[1, 0], &mut out), HDR_LEN);
        assert_eq!(u32_at(&out, 0), RESP_ERR_UNSPEC);
        assert_eq!(handle_ctrl(&[], &mut out), HDR_LEN);
    }

    #[test]
    fn config_space() {
        assert_eq!(config_byte(8), 1);
        assert_eq!(config_byte(0), 0);
        assert_eq!(config_byte(15), 0);
        assert_eq!(config_byte(16), 0);
    }
}
