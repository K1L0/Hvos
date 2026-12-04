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
    let mut hdr = [0u8; HDR_LEN];
    let n = req.len().min(HDR_LEN);
    hdr[..n].copy_from_slice(&req[..n]);
    let ty = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    if req.len() >= HDR_LEN && ty == CMD_GET_DISPLAY_INFO {
        out.fill(0);
        put_hdr(out, RESP_OK_DISPLAY_INFO, &hdr);
        let one = &mut out[HDR_LEN..HDR_LEN + DISPLAY_ONE_LEN];
        // rect x, y = 0; width, height; enabled = 1; flags = 0.
        one[8..12].copy_from_slice(&DISPLAY_WIDTH.to_le_bytes());
        one[12..16].copy_from_slice(&DISPLAY_HEIGHT.to_le_bytes());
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
