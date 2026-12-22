//! virtio-gpu 2D resource commands (15.1): `RESOURCE_CREATE_2D`, `RESOURCE_UNREF`,
//! `SET_SCANOUT`, `RESOURCE_FLUSH`, `TRANSFER_TO_HOST_2D`, `RESOURCE_ATTACH_BACKING` and
//! `RESOURCE_DETACH_BACKING`.
//!
//! Resources own no host frames: their pixels live in guest RAM, described by a scatter-gather
//! list of `(gpa, len)` entries kept in a heap `Vec`. Dropping a resource (UNREF, DETACH,
//! device reset, domain destroy) therefore leaks nothing. `TRANSFER_TO_HOST_2D` validates and
//! counts only; `RESOURCE_FLUSH` reads the backing directly and blits the dirty rectangle into
//! the host framebuffer, clamped to the scanout rectangle and the host framebuffer bounds.

use crate::gpu::{self, DISPLAY_INFO_LEN, HDR_LEN, RESP_ERR_UNSPEC, RESP_OK_NODATA};
use alloc::vec::Vec;

pub const CMD_RESOURCE_CREATE_2D: u32 = 0x0101;
pub const CMD_RESOURCE_UNREF: u32 = 0x0102;
pub const CMD_SET_SCANOUT: u32 = 0x0103;
pub const CMD_RESOURCE_FLUSH: u32 = 0x0104;
pub const CMD_TRANSFER_TO_HOST_2D: u32 = 0x0105;
pub const CMD_RESOURCE_ATTACH_BACKING: u32 = 0x0106;
pub const CMD_RESOURCE_DETACH_BACKING: u32 = 0x0107;

pub const RESP_ERR_OUT_OF_MEMORY: u32 = 0x1201;
pub const RESP_ERR_INVALID_SCANOUT_ID: u32 = 0x1202;
pub const RESP_ERR_INVALID_RESOURCE_ID: u32 = 0x1203;
pub const RESP_ERR_INVALID_PARAMETER: u32 = 0x1205;

/// `VIRTIO_GPU_FORMAT_B8G8R8A8_UNORM` / `B8G8R8X8_UNORM`.
pub const FORMAT_B8G8R8A8: u32 = 1;
pub const FORMAT_B8G8R8X8: u32 = 2;

pub const MAX_RESOURCES: usize = 32;
pub const MAX_BACKING_ENTRIES: u32 = 16384;
/// Largest width/height of a resource or viewport, in pixels (covers up to 8K/5K ultrawide).
pub const MAX_DIM: u32 = 8192;
/// Largest request the device reads (header + ATTACH_BACKING with `MAX_BACKING_ENTRIES`).
pub const MAX_REQ_LEN: usize = HDR_LEN + 8 + MAX_BACKING_ENTRIES as usize * 16;
/// Pixel strip width per stack buffer chunk during row blits (4 KiB stack; wider rows chunk cleanly).
const ROW_PX: usize = 1024;

/// Guest RAM read access (implemented by the hypervisor's `GuestRam`).
pub trait GuestMem {
    /// Fill `out` from guest-physical `gpa`; `None` if any byte is not guest RAM.
    fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()>;
}

/// Stream `src` (`len % 4 == 0`) sequentially into `dst` (WC VRAM) using aligned `u64` stores
/// wherever possible, with zero VRAM reads.
#[inline]
fn write_vram_wc(dst: &mut [u8], src: &[u8]) {
    debug_assert_eq!(dst.len(), src.len());
    let mut rem = dst.len();
    if rem == 0 {
        return;
    }
    let mut dp = dst.as_mut_ptr();
    let mut sp = src.as_ptr();

    // Align destination to 8 bytes if it starts on a 4-byte boundary.
    if rem >= 4 && ((dp as usize) & 7) == 4 {
        // SAFETY: `rem >= 4` keeps `sp` and `dp` in bounds; `dp` is 4-byte aligned.
        unsafe {
            let v = core::ptr::read_unaligned(sp as *const u32);
            core::ptr::write(dp as *mut u32, v);
            dp = dp.add(4);
            sp = sp.add(4);
        }
        rem -= 4;
    }
    if ((dp as usize) & 7) == 0 {
        while rem >= 8 {
            // SAFETY: `rem >= 8` keeps `sp` and `dp` in bounds; `dp` is 8-byte aligned.
            unsafe {
                let v = core::ptr::read_unaligned(sp as *const u64);
                core::ptr::write(dp as *mut u64, v);
                dp = dp.add(8);
                sp = sp.add(8);
            }
            rem -= 8;
        }
    }
    while rem >= 4 {
        // SAFETY: `rem >= 4` keeps `sp` and `dp` in bounds.
        unsafe {
            let v = core::ptr::read_unaligned(sp as *const u32);
            core::ptr::write_unaligned(dp as *mut u32, v);
            dp = dp.add(4);
            sp = sp.add(4);
        }
        rem -= 4;
    }
    if rem > 0 {
        // SAFETY: `rem` remaining bytes are within both slices.
        unsafe {
            core::ptr::copy_nonoverlapping(sp, dp, rem);
        }
    }
}

/// The host framebuffer as 32bpp BGRX pixels, with an optional compact RAM shadow buffer
/// (`width * height * 4` bytes, row stride `width * 4`) so blitters and cursor save-under
/// never perform uncached reads from PCIe VRAM.
///
/// When `scale > 1` or `(dst_x, dst_y) != (0, 0)`, logical coordinates `(0..width, 0..height)`
/// are expanded by an exact integer factor `scale` and placed at raw GOP origin `(dst_x, dst_y)`
/// directly inside the sequential WC VRAM write path while `shadow` stays compact at `width x height`.
pub struct HostFb<'a> {
    pub pixels: &'a mut [u8],
    pub shadow: Option<&'a mut [u8]>,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    /// When `true` and `shadow` is `None`, never read from `pixels` for diff checks (avoids
    /// uncached PCIe VRAM read stalls on huge uncapped surfaces).
    pub write_only_vram: bool,
    /// Exact integer scale factor (`1`, `2`, `3`, ...; values `< 1` treated as `1`).
    pub scale: u32,
    /// Centered horizontal destination offset in raw GOP pixels.
    pub dst_x: u32,
    /// Centered vertical destination offset in raw GOP pixels.
    pub dst_y: u32,
}

impl<'a> HostFb<'a> {
    /// Construct a plain 1x `HostFb` without a shadow buffer (used by tests and panic rendering).
    pub fn new(pixels: &'a mut [u8], width: u32, height: u32, pitch: u32) -> Self {
        Self {
            pixels,
            shadow: None,
            width,
            height,
            pitch,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
        }
    }

    #[inline]
    fn scale_factor(&self) -> usize {
        self.scale.max(1) as usize
    }

    #[inline]
    fn vram_off(&self, x: usize, y: usize) -> usize {
        let s = self.scale_factor();
        let py = self.dst_y as usize + y * s;
        let px = self.dst_x as usize + x * s;
        py * self.pitch as usize + px * 4
    }

    #[inline]
    fn shadow_off(&self, x: usize, y: usize) -> usize {
        y * (self.width as usize * 4) + x * 4
    }

    /// Write a single 32bpp BGRX pixel at logical `(x, y)` to WC VRAM only (preserving `shadow`).
    #[inline]
    fn put_px_vram_only(&mut self, x: usize, y: usize, bgrx: [u8; 4]) -> bool {
        let s = self.scale_factor();
        let pitch = self.pitch as usize;
        if s == 1 {
            let voff = (self.dst_y as usize + y) * pitch + (self.dst_x as usize + x) * 4;
            let Some(d) = self.pixels.get_mut(voff..voff + 4) else {
                return false;
            };
            write_vram_wc(d, &bgrx);
            return true;
        }
        let py0 = self.dst_y as usize + y * s;
        let px0 = self.dst_x as usize + x * s;
        let mut blk = [0u8; 16];
        let rep = s.min(4);
        for i in 0..rep {
            blk[i * 4..i * 4 + 4].copy_from_slice(&bgrx);
        }
        for sy in 0..s {
            let row_off = (py0 + sy) * pitch + px0 * 4;
            if s <= 4 {
                let Some(d) = self.pixels.get_mut(row_off..row_off + s * 4) else {
                    return false;
                };
                write_vram_wc(d, &blk[..s * 4]);
            } else {
                for sx in 0..s {
                    let o = row_off + sx * 4;
                    let Some(d) = self.pixels.get_mut(o..o + 4) else {
                        return false;
                    };
                    write_vram_wc(d, &bgrx);
                }
            }
        }
        true
    }

    /// Write a single 32bpp BGRX pixel at `(x, y)` to both VRAM and the RAM shadow (if present).
    #[inline]
    fn put_px(&mut self, x: usize, y: usize, bgrx: [u8; 4]) -> bool {
        if !self.put_px_vram_only(x, y, bgrx) {
            return false;
        }
        if let Some(ref mut s) = self.shadow {
            let soff = y * (self.width as usize * 4) + x * 4;
            if let Some(sd) = s.get_mut(soff..soff + 4) {
                sd.copy_from_slice(&bgrx);
            }
        }
        true
    }

    /// Write a contiguous horizontal logical row span (`src.len()` bytes) starting at `(x, y)`
    /// to WC VRAM only (expanded by `self.scale` and offset by `(dst_x, dst_y)`), leaving
    /// `self.shadow` untouched. Zero VRAM reads.
    fn write_row_vram_only(&mut self, x: usize, y: usize, src: &[u8]) -> bool {
        let px_cnt = src.len() / 4;
        if px_cnt == 0 {
            return true;
        }
        let s = self.scale_factor();
        let pitch = self.pitch as usize;
        let dst_x = self.dst_x as usize;
        let dst_y = self.dst_y as usize;
        if s == 1 {
            let voff = (dst_y + y) * pitch + (dst_x + x) * 4;
            let byte_len = px_cnt * 4;
            let Some(d) = self.pixels.get_mut(voff..voff + byte_len) else {
                return false;
            };
            write_vram_wc(d, &src[..byte_len]);
            return true;
        }

        // 4 KiB stack expansion strip: holds up to 1024 physical 32bpp pixels (512 u64s).
        let mut exp = [0u64; 512];
        let py0 = dst_y + y * s;
        if s == 2 {
            let mut off = 0usize;
            while off < px_cnt {
                let k = (px_cnt - off).min(512);
                for (i, dst_w) in exp[..k].iter_mut().enumerate() {
                    let so = (off + i) * 4;
                    let p = u32::from_ne_bytes([src[so], src[so + 1], src[so + 2], src[so + 3]]);
                    *dst_w = u64::from(p) | (u64::from(p) << 32);
                }
                let byte_len = k * 8;
                // SAFETY: `exp` is a local `[u64; 512]` (4096 bytes) and `byte_len <= 4096`.
                let exp_bytes =
                    unsafe { core::slice::from_raw_parts(exp.as_ptr() as *const u8, byte_len) };
                let px0 = dst_x + (x + off) * 2;
                for sy in 0..2 {
                    let voff = (py0 + sy) * pitch + px0 * 4;
                    let Some(d) = self.pixels.get_mut(voff..voff + byte_len) else {
                        return false;
                    };
                    write_vram_wc(d, exp_bytes);
                }
                off += k;
            }
            return true;
        }

        if s == 3 {
            let mut off = 0usize;
            while off < px_cnt {
                let k = (px_cnt - off).min(340);
                let pairs = k / 2;
                for i in 0..pairs {
                    let so = (off + i * 2) * 4;
                    let p0 = u32::from_ne_bytes([src[so], src[so + 1], src[so + 2], src[so + 3]]);
                    let p1 =
                        u32::from_ne_bytes([src[so + 4], src[so + 5], src[so + 6], src[so + 7]]);
                    exp[i * 3] = u64::from(p0) | (u64::from(p0) << 32);
                    exp[i * 3 + 1] = u64::from(p0) | (u64::from(p1) << 32);
                    exp[i * 3 + 2] = u64::from(p1) | (u64::from(p1) << 32);
                }
                if (k & 1) != 0 {
                    let so = (off + pairs * 2) * 4;
                    let p = u32::from_ne_bytes([src[so], src[so + 1], src[so + 2], src[so + 3]]);
                    exp[pairs * 3] = u64::from(p) | (u64::from(p) << 32);
                    exp[pairs * 3 + 1] = u64::from(p);
                }
                let byte_len = k * 12;
                // SAFETY: `exp` is `[u64; 512]` (4096 bytes) and `k <= 340 => byte_len <= 4080`.
                let exp_bytes =
                    unsafe { core::slice::from_raw_parts(exp.as_ptr() as *const u8, byte_len) };
                let px0 = dst_x + (x + off) * 3;
                for sy in 0..3 {
                    let voff = (py0 + sy) * pitch + px0 * 4;
                    let Some(d) = self.pixels.get_mut(voff..voff + byte_len) else {
                        return false;
                    };
                    write_vram_wc(d, exp_bytes);
                }
                off += k;
            }
            return true;
        }

        // Generic integer scale fallback (e.g. 4x on 8K).
        let mut exp32 = [0u32; 1024];
        let max_k = (1024 / s).max(1);
        let mut off = 0usize;
        while off < px_cnt {
            let k = (px_cnt - off).min(max_k);
            for i in 0..k {
                let so = (off + i) * 4;
                let p = u32::from_ne_bytes([src[so], src[so + 1], src[so + 2], src[so + 3]]);
                let base = i * s;
                for r in 0..s {
                    exp32[base + r] = p;
                }
            }
            let byte_len = k * s * 4;
            // SAFETY: `exp32` is `[u32; 1024]` (4096 bytes) and `k * s <= 1024`.
            let exp_bytes =
                unsafe { core::slice::from_raw_parts(exp32.as_ptr() as *const u8, byte_len) };
            let px0 = dst_x + (x + off) * s;
            for sy in 0..s {
                let voff = (py0 + sy) * pitch + px0 * 4;
                let Some(d) = self.pixels.get_mut(voff..voff + byte_len) else {
                    return false;
                };
                write_vram_wc(d, exp_bytes);
            }
            off += k;
        }
        true
    }

    /// Write a contiguous horizontal row span (`src.len()` bytes) starting at `(x, y)` to both
    /// VRAM (sequential integer-scaled WC writes) and the RAM shadow (if present).
    #[inline]
    fn write_row(&mut self, x: usize, y: usize, src: &[u8]) -> bool {
        if !self.write_row_vram_only(x, y, src) {
            return false;
        }
        if let Some(ref mut s) = self.shadow {
            let soff = y * (self.width as usize * 4) + x * 4;
            if let Some(sd) = s.get_mut(soff..soff + src.len()) {
                sd.copy_from_slice(src);
            }
        }
        true
    }

    /// Re-flush the entire logical RAM shadow buffer to WC VRAM at the current `(scale, dst_x, dst_y)`
    /// (used after a runtime `fb-scale` change; zero VRAM reads).
    pub fn flush_shadow_to_vram(&mut self) {
        let (w, h) = (self.width as usize, self.height as usize);
        let Some(shadow) = self.shadow.take() else {
            return;
        };
        let row_bytes = w * 4;
        for y in 0..h {
            let off = y * row_bytes;
            if let Some(row) = shadow.get(off..off + row_bytes) {
                let _ = self.write_row_vram_only(0, y, row);
            }
        }
        self.shadow = Some(shadow);
    }

    /// Read a horizontal row span for pixel-diff comparison: prefers the cached RAM `shadow`,
    /// returns `None` if `write_only_vram` is set without a shadow (never stalls on PCIe VRAM
    /// reads), and falls back to `pixels` for 1x RAM-backed test buffers.
    #[inline]
    fn read_row_for_diff(&self, x: usize, y: usize, byte_len: usize) -> Option<&[u8]> {
        if let Some(ref s) = self.shadow {
            let soff = self.shadow_off(x, y);
            return s.get(soff..soff + byte_len);
        }
        if self.write_only_vram || self.scale_factor() != 1 {
            return None;
        }
        let voff = self.vram_off(x, y);
        self.pixels.get(voff..voff + byte_len)
    }

    /// Read one non-cursor background pixel at `(x, y)` for `CursorOverlay::compose` (prefers
    /// the RAM shadow so cursor movement never reads PCIe VRAM).
    #[inline]
    fn read_px_for_cursor(&self, x: usize, y: usize) -> Option<u32> {
        if let Some(ref s) = self.shadow {
            let soff = self.shadow_off(x, y);
            let p = s.get(soff..soff + 4)?;
            return Some(u32::from_le_bytes([p[0], p[1], p[2], p[3]]));
        }
        let voff = self.vram_off(x, y);
        let p = self.pixels.get(voff..voff + 4)?;
        Some(u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
    }
}

/// Hardened UEFI GOP / Limine framebuffer handoff geometry (card 44.2): validated `(width,
/// height, pitch)` plus the usable byte length. Rejects zero/absurd dimensions, a pitch that is
/// not a multiple of 4 bytes or smaller than `width * 4`, a `pitch * height` overflow, and clamps
/// the height to whatever the pixel buffer can actually address (a GOP mode whose reported
/// height exceeds the mapped framebuffer must never let the compositor paint out of bounds).
pub fn sanitize_host_fb(
    pixels_len: usize,
    width: u64,
    height: u64,
    pitch: u64,
) -> Option<(u32, u32, u32)> {
    const MAX_DIM: u64 = 16_384;
    if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM {
        return None;
    }
    if pitch < width.saturating_mul(4) || pitch % 4 != 0 || pitch > u32::MAX as u64 {
        return None;
    }
    let stride = pitch as u32;
    let row_bytes = stride as u64;
    if row_bytes.checked_mul(height).is_none() {
        return None;
    }
    // Clamp the height to the bytes the framebuffer actually backs (partial last row dropped).
    let usable_rows = (pixels_len as u64) / row_bytes;
    if usable_rows == 0 {
        return None;
    }
    let eff_h = height.min(usable_rows).min(u32::MAX as u64) as u32;
    Some((width as u32, eff_h, stride))
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Rect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl Rect {
    fn parse(b: &[u8]) -> Rect {
        Rect {
            x: u32_at(b, 0),
            y: u32_at(b, 4),
            w: u32_at(b, 8),
            h: u32_at(b, 12),
        }
    }

    fn end_x(&self) -> u64 {
        self.x as u64 + self.w as u64
    }

    fn end_y(&self) -> u64 {
        self.y as u64 + self.h as u64
    }

    fn within(&self, w: u32, h: u32) -> bool {
        self.end_x() <= w as u64 && self.end_y() <= h as u64
    }

    fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.end_x().min(o.end_x());
        let y1 = self.end_y().min(o.end_y());
        if x1 <= x0 as u64 || y1 <= y0 as u64 {
            return None;
        }
        Some(Rect {
            x: x0,
            y: y0,
            w: (x1 - x0 as u64) as u32,
            h: (y1 - y0 as u64) as u32,
        })
    }
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

struct Resource {
    id: u32,
    width: u32,
    height: u32,
    backing: Vec<(u64, u32)>,
}

impl Resource {
    fn stride(&self) -> u64 {
        self.width as u64 * 4
    }

    fn backing_len(&self) -> u64 {
        self.backing.iter().map(|&(_, l)| l as u64).sum()
    }

    /// Read `out.len()` bytes at byte `off` of the (scatter-gather) backing.
    fn read(&self, mem: &dyn GuestMem, mut off: u64, out: &mut [u8]) -> Option<()> {
        let mut done = 0usize;
        for &(addr, len) in &self.backing {
            if done == out.len() {
                break;
            }
            let len = len as u64;
            if off >= len {
                off -= len;
                continue;
            }
            let n = ((len - off) as usize).min(out.len() - done);
            mem.read(addr + off, &mut out[done..done + n])?;
            done += n;
            off = 0;
        }
        (done == out.len()).then_some(())
    }
}

/// Host-framebuffer size the default (full-screen) viewport covers.
pub const FULL_W: u32 = 1280;
pub const FULL_H: u32 = 800;
/// Width of the trust-domain border drawn around a tiled viewport.
pub const BORDER_PX: u32 = 4;

/// Where a domain's scanout lands on the host framebuffer (card 16.0). The default is the full
/// screen, which keeps the plain 1:1 blit; anything smaller is nearest-neighbour scaled into
/// `(x, y, w, h)` with a `BORDER_PX` frame of `border_argb` drawn just outside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanoutViewport {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub border_argb: u32,
    pub visible: bool,
}

impl ScanoutViewport {
    pub const FULL: Self = Self {
        x: 0,
        y: 0,
        w: FULL_W,
        h: FULL_H,
        border_argb: 0,
        visible: true,
    };

    /// True when flushes take the unscaled full-screen path (origin at `(0, 0)` with no trust
    /// border; compositor viewports below the top bar always use `blit_tiled`, even on >=1080p).
    pub fn is_fullscreen(&self) -> bool {
        self.x == 0 && self.y == 0 && self.border_argb == 0 && self.w >= FULL_W && self.h >= FULL_H
    }

    /// Acceptable rectangle: non-empty and inside the `MAX_DIM` square.
    pub fn is_valid(&self) -> bool {
        self.w != 0
            && self.h != 0
            && self.w <= MAX_DIM
            && self.h <= MAX_DIM
            && self.x <= MAX_DIM
            && self.y <= MAX_DIM
    }
}

impl Default for ScanoutViewport {
    fn default() -> Self {
        Self::FULL
    }
}

/// Per-domain dirty bounding box accumulated across guest `RESOURCE_FLUSH` calls (card 34.1).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl DirtyRect {
    pub const EMPTY: Self = Self {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };

    pub const fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    pub const fn area(&self) -> u64 {
        self.w as u64 * self.h as u64
    }

    const fn from_rect(r: &Rect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        }
    }

    const fn to_rect(self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
        }
    }

    /// Bounding-box union of two dirty rectangles.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self
            .x
            .saturating_add(self.w)
            .max(other.x.saturating_add(other.w));
        let y1 = self
            .y
            .saturating_add(self.h)
            .max(other.y.saturating_add(other.h));
        Self {
            x: x0,
            y: y0,
            w: x1.saturating_sub(x0),
            h: y1.saturating_sub(y0),
        }
    }
}

/// Failure of an explicit sub-rectangle blit (card 42.1): empty/out-of-scanout source, no
/// scanout resource, or no usable destination pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlitRectError {
    Invalid,
}

/// Counters of what the scanout has displayed.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Stats {
    /// `RESOURCE_FLUSH` commands that hit the scanout resource.
    pub flushes: u64,
    /// `TRANSFER_TO_HOST_2D` commands accepted.
    pub transfers: u64,
    /// Pixels read from the resource by flushes.
    pub blit_px: u64,
    /// Of those, pixels whose RGB part is not zero.
    pub nonzero_px: u64,
    /// Running FNV-1a over the flushed RGB pixels.
    pub checksum: u32,
    /// Host pixels written by flushes through a non-fullscreen viewport.
    pub tiled_px: u64,
    /// Partial/dirty-rect flushes (smaller than full scanout, card 34.1).
    pub dirty_flushes: u64,
    /// Cumulative full-viewport pixel count equivalent across all flushes (card 34.1).
    pub full_equiv_px: u64,
    /// Exact cumulative pixels actually copied/flushed into the host framebuffer (card 34.1).
    pub actual_blitted_px: u64,
}

impl Stats {
    /// Percentage reduction in blitted pixels vs. full-viewport blits (`0..=100`, card 34.1).
    pub const fn blit_reduction_pct(&self) -> u32 {
        if self.full_equiv_px == 0 {
            return 0;
        }
        let saved = self.full_equiv_px.saturating_sub(self.actual_blitted_px);
        ((saved.saturating_mul(100)) / self.full_equiv_px) as u32
    }
}

const FNV_BASIS: u32 = 0x811c_9dc5;

/// 2D device state: resource table and the single scanout.
pub struct Gpu2d {
    resources: Vec<Resource>,
    scanout_res: u32,
    scanout: Rect,
    pub viewport: ScanoutViewport,
    pub dirty: DirtyRect,
    /// Guest damage accumulated since the last `take_dirty` (card 42.1). Unlike `dirty`, this
    /// is not cleared by an eager `RESOURCE_FLUSH` blit: it survives until dom0 consumes it via
    /// `FOCUS_TAKE_DIRTY_RECT`, so the compositor can drive its own clipped blits.
    pub pending: DirtyRect,
    /// Monotonic count of damage events observed on this scanout (card 42.1).
    pub pending_seq: u64,
    pub force_full_blit: bool,
    pub stats: Stats,
}

impl Default for Gpu2d {
    fn default() -> Self {
        Self::new()
    }
}

/// True when `cmd_ty` may write to the host framebuffer inside [`Gpu2d::handle_ctrl`] (card 47.1).
/// Only `CMD_RESOURCE_FLUSH` touches `fb`; all other control commands operate purely on 2D state
/// and can skip host-fb locking / cursor lifting.
pub const fn ctrl_uses_host_fb(cmd_ty: u32) -> bool {
    cmd_ty == CMD_RESOURCE_FLUSH
}

impl Gpu2d {
    pub const fn new() -> Self {
        Self {
            resources: Vec::new(),
            scanout_res: 0,
            scanout: Rect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            viewport: ScanoutViewport::FULL,
            dirty: DirtyRect::EMPTY,
            pending: DirtyRect::EMPTY,
            pending_seq: 0,
            force_full_blit: true,
            stats: Stats {
                flushes: 0,
                transfers: 0,
                blit_px: 0,
                nonzero_px: 0,
                checksum: FNV_BASIS,
                tiled_px: 0,
                dirty_flushes: 0,
                full_equiv_px: 0,
                actual_blitted_px: 0,
            },
        }
    }

    /// Drop every resource and the scanout (device reset); statistics are kept.
    pub fn reset(&mut self) {
        self.resources = Vec::new();
        self.scanout_res = 0;
        self.scanout = Rect::default();
        self.dirty = DirtyRect::EMPTY;
        self.pending = DirtyRect::EMPTY;
        self.force_full_blit = true;
    }

    /// Mark the viewport as requiring a full repaint on the next flush or `blit_dirty_or_full`
    /// (called on initial attach, viewport change, or tab switch, card 34.1).
    pub fn mark_full_dirty(&mut self) {
        self.force_full_blit = true;
        if self.scanout.w > 0 && self.scanout.h > 0 {
            let full = DirtyRect::from_rect(&self.scanout);
            self.dirty = full;
            self.note_pending(full);
        }
    }

    /// Union `r` into the pending damage box and bump the damage sequence (card 42.1).
    fn note_pending(&mut self, r: DirtyRect) {
        if r.is_empty() {
            return;
        }
        self.pending = self.pending.union(r);
        self.pending_seq = self.pending_seq.wrapping_add(1);
    }

    /// Record a `RESOURCE_FLUSH` rectangle. The Linux virtio-gpu driver flushes the whole
    /// resource, so a full-resource flush only contributes damage when nothing more precise is
    /// pending; a partial flush always does (card 42.1).
    fn note_flush(&mut self, vis: DirtyRect) {
        let full = DirtyRect::from_rect(&self.scanout);
        if vis.w < full.w || vis.h < full.h {
            self.note_pending(vis);
        } else if self.pending.is_empty() {
            self.note_pending(full);
        }
    }

    /// Consume the pending guest damage rectangle and return it with the damage sequence
    /// (card 42.1). Returns `(empty, seq)` when nothing changed since the last take.
    pub fn take_dirty(&mut self) -> (DirtyRect, u64) {
        let r = core::mem::replace(&mut self.pending, DirtyRect::EMPTY);
        (r, self.pending_seq)
    }

    /// Peek at the pending guest damage rectangle without consuming it (card 42.1).
    pub fn pending_dirty(&self) -> (DirtyRect, u64) {
        (self.pending, self.pending_seq)
    }

    /// True when a subsequent `blit_dirty_or_full(..., false)` has actual dirty or full-blit work.
    #[inline]
    pub fn has_pending_blit(&self) -> bool {
        self.force_full_blit || !self.dirty.is_empty()
    }

    /// Explicit 1:1 sub-rectangle blit of the scanout into `fb` (card 42.1). `src_*` address the
    /// scanout resource, `dst_*` the host framebuffer; both edges are clipped, so an oversized
    /// request copies only the visible pixels instead of faulting. Returns the pixel count.
    pub fn blit_rect(
        &mut self,
        mem: &dyn GuestMem,
        fb: &mut HostFb,
        src_x: u32,
        src_y: u32,
        dst_x: u32,
        dst_y: u32,
        width: u32,
        height: u32,
    ) -> Result<u64, BlitRectError> {
        if width == 0 || height == 0 {
            return Err(BlitRectError::Invalid);
        }
        if self.scanout.w == 0 || self.scanout.h == 0 {
            return Err(BlitRectError::Invalid);
        }
        let Some(r) = self.find(self.scanout_res) else {
            return Err(BlitRectError::Invalid);
        };
        if r.backing.is_empty() {
            return Err(BlitRectError::Invalid);
        }
        let req = Rect {
            x: src_x,
            y: src_y,
            w: width,
            h: height,
        };
        let Some(vis) = req.intersect(&self.scanout) else {
            return Err(BlitRectError::Invalid);
        };
        let dx = dst_x as u64 + (vis.x - src_x) as u64;
        let dy = dst_y as u64 + (vis.y - src_y) as u64;
        if dx >= fb.width as u64 || dy >= fb.height as u64 {
            return Err(BlitRectError::Invalid);
        }
        let cols = (vis.w as u64).min(fb.width as u64 - dx) as usize;
        let rows = vis.h as u64;
        if cols == 0 {
            return Err(BlitRectError::Invalid);
        }
        let mut stats = self.stats;
        let mut done = 0u64;
        let mut row = [0u8; ROW_PX * 4];
        for ry in 0..rows {
            let hy = dy + ry;
            if hy >= fb.height as u64 {
                break;
            }
            let mut col = 0usize;
            while col < cols {
                let n = (cols - col).min(ROW_PX);
                let off = (vis.y as u64 + ry) * r.stride() + (vis.x as u64 + col as u64) * 4;
                if r.read(mem, off, &mut row[..n * 4]).is_none() {
                    break; // unreadable guest page: skip the rest of this row
                }
                if !fb.write_row(dx as usize + col, hy as usize, &row[..n * 4]) {
                    break;
                }
                for px in row[..n * 4].chunks_exact(4) {
                    let rgb = u32_at(px, 0) & 0x00FF_FFFF;
                    stats.blit_px += 1;
                    stats.actual_blitted_px += 1;
                    if rgb != 0 {
                        stats.nonzero_px += 1;
                    }
                    stats.checksum = (stats.checksum ^ rgb).wrapping_mul(0x0100_0193);
                }
                done += n as u64;
                col += n;
            }
        }
        self.stats = stats;
        Ok(done)
    }

    /// Explicitly blit either the accumulated `dirty` bounding box or the full scanout
    /// (`force_full || self.force_full_blit`) to `fb`. Returns pixels blitted.
    pub fn blit_dirty_or_full(
        &mut self,
        mem: &dyn GuestMem,
        fb: Option<&mut HostFb>,
        force_full: bool,
    ) -> u64 {
        let Some(r) = self.find(self.scanout_res) else {
            return 0;
        };
        if r.backing.is_empty() || self.scanout.w == 0 || self.scanout.h == 0 {
            return 0;
        }
        let do_full = force_full || self.force_full_blit;
        let rect = if do_full {
            self.scanout
        } else if !self.dirty.is_empty() {
            self.dirty.to_rect()
        } else {
            return 0;
        };
        let Some(vis) = rect.intersect(&self.scanout) else {
            return 0;
        };
        let vp = self.viewport;
        let mut stats = self.stats;
        let before = stats.actual_blitted_px;
        if !vp.visible || !vp.is_fullscreen() {
            if vp.visible {
                let mut damage = None;
                blit_tiled(
                    r,
                    &vis,
                    &self.scanout,
                    &vp,
                    do_full,
                    mem,
                    fb,
                    &mut stats,
                    &mut damage,
                );
            }
        } else {
            blit(r, &vis, &self.scanout, mem, fb, &mut stats);
        }
        self.stats = stats;
        self.dirty = DirtyRect::EMPTY;
        self.force_full_blit = false;
        stats.actual_blitted_px.saturating_sub(before)
    }

    pub fn resource_count(&self) -> usize {
        self.resources.len()
    }

    /// Resource currently shown on the scanout (0 = none).
    pub fn scanout_resource(&self) -> u32 {
        self.scanout_res
    }

    fn find(&self, id: u32) -> Option<&Resource> {
        self.resources.iter().find(|r| r.id == id)
    }

    /// Execute one control command; the reply goes to `out`. Returns the reply length.
    pub fn handle_ctrl(
        &mut self,
        req: &[u8],
        mem: &dyn GuestMem,
        fb: Option<&mut HostFb>,
        out: &mut [u8; DISPLAY_INFO_LEN],
    ) -> usize {
        if req.len() < HDR_LEN {
            return gpu::handle_ctrl(req, out);
        }
        let ty = u32_at(req, 0);
        let body = &req[HDR_LEN..];
        let resp = match ty {
            CMD_RESOURCE_CREATE_2D => self.create(body),
            CMD_RESOURCE_UNREF => self.unref(body),
            CMD_SET_SCANOUT => self.set_scanout(body),
            CMD_RESOURCE_FLUSH => self.flush(body, mem, fb),
            CMD_TRANSFER_TO_HOST_2D => self.transfer(body),
            CMD_RESOURCE_ATTACH_BACKING => self.attach(body),
            CMD_RESOURCE_DETACH_BACKING => self.detach(body),
            _ => return gpu::handle_ctrl(req, out),
        };
        gpu::put_hdr(out, resp, &req[..HDR_LEN]);
        HDR_LEN
    }

    /// Record a `CMD_RESOURCE_FLUSH` into the pending/dirty bounding box without performing a
    /// synchronous host framebuffer blit. Used to coalesce bursts of flushes within a single
    /// virtqueue notify so the compositor can blit the union once instead of stalling under `cli`.
    pub fn coalesce_flush(&mut self, req: &[u8], out: &mut [u8; DISPLAY_INFO_LEN]) -> usize {
        if req.len() < HDR_LEN + 24 {
            return gpu::handle_ctrl(req, out);
        }
        let b = &req[HDR_LEN..];
        let rect = Rect::parse(b);
        let id = u32_at(b, 16);
        let resp = match self.find(id) {
            None => RESP_ERR_INVALID_RESOURCE_ID,
            Some(r) if !rect.within(r.width, r.height) => RESP_ERR_INVALID_PARAMETER,
            Some(_) => {
                if id == self.scanout_res {
                    self.stats.flushes += 1;
                    if let Some(vis) = rect.intersect(&self.scanout) {
                        let dr = DirtyRect::from_rect(&vis);
                        self.dirty = self.dirty.union(dr);
                        self.note_flush(dr);
                    }
                }
                RESP_OK_NODATA
            }
        };
        gpu::put_hdr(out, resp, &req[..HDR_LEN]);
        HDR_LEN
    }

    fn create(&mut self, b: &[u8]) -> u32 {
        if b.len() < 16 {
            return RESP_ERR_UNSPEC;
        }
        let (id, format, width, height) = (u32_at(b, 0), u32_at(b, 4), u32_at(b, 8), u32_at(b, 12));
        if id == 0 || self.find(id).is_some() {
            return RESP_ERR_INVALID_RESOURCE_ID;
        }
        if (format != FORMAT_B8G8R8A8 && format != FORMAT_B8G8R8X8)
            || width == 0
            || height == 0
            || width > MAX_DIM
            || height > MAX_DIM
        {
            return RESP_ERR_INVALID_PARAMETER;
        }
        if self.resources.len() >= MAX_RESOURCES {
            return RESP_ERR_OUT_OF_MEMORY;
        }
        self.resources.push(Resource {
            id,
            width,
            height,
            backing: Vec::new(),
        });
        RESP_OK_NODATA
    }

    fn unref(&mut self, b: &[u8]) -> u32 {
        if b.len() < 8 {
            return RESP_ERR_UNSPEC;
        }
        let id = u32_at(b, 0);
        let Some(i) = self.resources.iter().position(|r| r.id == id) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        self.resources.swap_remove(i);
        if self.scanout_res == id {
            self.scanout_res = 0;
            self.scanout = Rect::default();
        }
        RESP_OK_NODATA
    }

    fn set_scanout(&mut self, b: &[u8]) -> u32 {
        if b.len() < 24 {
            return RESP_ERR_UNSPEC;
        }
        let rect = Rect::parse(b);
        let (scanout_id, id) = (u32_at(b, 16), u32_at(b, 20));
        if scanout_id >= gpu::NUM_SCANOUTS {
            return RESP_ERR_INVALID_SCANOUT_ID;
        }
        if id == 0 {
            self.scanout_res = 0;
            self.scanout = Rect::default();
            return RESP_OK_NODATA;
        }
        let Some(r) = self.find(id) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        if rect.w == 0 || rect.h == 0 || !rect.within(r.width, r.height) {
            return RESP_ERR_INVALID_PARAMETER;
        }
        self.scanout_res = id;
        self.scanout = rect;
        RESP_OK_NODATA
    }

    fn transfer(&mut self, b: &[u8]) -> u32 {
        if b.len() < 32 {
            return RESP_ERR_UNSPEC;
        }
        let rect = Rect::parse(b);
        let (offset, id) = (u64_at(b, 16), u32_at(b, 24));
        let Some(r) = self.find(id) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        if !rect.within(r.width, r.height) || r.backing.is_empty() {
            return RESP_ERR_INVALID_PARAMETER;
        }
        if rect.w != 0 && rect.h != 0 {
            // The last byte read must lie in the backing.
            let last = offset
                .checked_add((rect.h as u64 - 1) * r.stride())
                .and_then(|v| v.checked_add(rect.w as u64 * 4));
            if last.is_none_or(|l| l > r.backing_len()) {
                return RESP_ERR_INVALID_PARAMETER;
            }
        }
        if id == self.scanout_res && rect.w > 0 && rect.h > 0 {
            self.dirty = self.dirty.union(DirtyRect::from_rect(&rect));
        }
        self.stats.transfers += 1;
        RESP_OK_NODATA
    }

    fn attach(&mut self, b: &[u8]) -> u32 {
        if b.len() < 8 {
            return RESP_ERR_UNSPEC;
        }
        let (id, n) = (u32_at(b, 0), u32_at(b, 4));
        let Some(i) = self.resources.iter().position(|r| r.id == id) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        if n == 0 || n > MAX_BACKING_ENTRIES || b.len() < 8 + n as usize * 16 {
            return RESP_ERR_INVALID_PARAMETER;
        }
        if !self.resources[i].backing.is_empty() {
            return RESP_ERR_UNSPEC;
        }
        let mut v = Vec::new();
        if v.try_reserve_exact(n as usize).is_err() {
            return RESP_ERR_OUT_OF_MEMORY;
        }
        for e in b[8..8 + n as usize * 16].chunks_exact(16) {
            let (addr, len) = (u64_at(e, 0), u32_at(e, 8));
            if len == 0 || addr.checked_add(len as u64).is_none() {
                return RESP_ERR_INVALID_PARAMETER;
            }
            v.push((addr, len));
        }
        let total: u64 = v.iter().map(|&(_, l)| l as u64).sum();
        let r = &mut self.resources[i];
        if total < r.stride() * r.height as u64 {
            return RESP_ERR_INVALID_PARAMETER;
        }
        r.backing = v;
        RESP_OK_NODATA
    }

    fn detach(&mut self, b: &[u8]) -> u32 {
        if b.len() < 8 {
            return RESP_ERR_UNSPEC;
        }
        let id = u32_at(b, 0);
        match self.resources.iter_mut().find(|r| r.id == id) {
            Some(r) => {
                r.backing = Vec::new();
                RESP_OK_NODATA
            }
            None => RESP_ERR_INVALID_RESOURCE_ID,
        }
    }

    fn flush(&mut self, b: &[u8], mem: &dyn GuestMem, fb: Option<&mut HostFb>) -> u32 {
        if b.len() < 24 {
            return RESP_ERR_UNSPEC;
        }
        let rect = Rect::parse(b);
        let id = u32_at(b, 16);
        let Some(r) = self.find(id) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        if !rect.within(r.width, r.height) {
            return RESP_ERR_INVALID_PARAMETER;
        }
        if id != self.scanout_res {
            return RESP_OK_NODATA; // not displayed: nothing to do
        }
        let mut stats = self.stats;
        stats.flushes += 1;
        let vp = self.viewport;
        let scanout_area = self.scanout.w as u64 * self.scanout.h as u64;
        if !vp.visible || !vp.is_fullscreen() {
            if vp.visible
                && !r.backing.is_empty()
                && let Some(vis) = rect.intersect(&self.scanout)
            {
                let full_equiv = vp.w as u64 * vp.h as u64;
                stats.full_equiv_px = stats.full_equiv_px.saturating_add(full_equiv);
                let blit_vis = if self.force_full_blit {
                    self.scanout
                } else if !self.dirty.is_empty() {
                    vis.intersect(&self.dirty.to_rect()).unwrap_or(vis)
                } else {
                    vis
                };
                let do_full = self.force_full_blit;
                let before_actual = stats.actual_blitted_px;
                let mut damage = None;
                blit_tiled(
                    r,
                    &blit_vis,
                    &self.scanout,
                    &vp,
                    do_full,
                    mem,
                    fb,
                    &mut stats,
                    &mut damage,
                );
                let delta_actual = stats.actual_blitted_px.saturating_sub(before_actual);
                if !do_full && delta_actual < full_equiv {
                    stats.dirty_flushes += 1;
                }
                match damage {
                    Some(d) => self.note_pending(DirtyRect::from_rect(&d)),
                    None => self.note_flush(DirtyRect::from_rect(&vis)),
                }
                self.dirty = DirtyRect::EMPTY;
                self.force_full_blit = false;
            }
            self.stats = stats;
            return RESP_OK_NODATA;
        }
        if let Some(vis) = rect.intersect(&self.scanout)
            && !r.backing.is_empty()
        {
            stats.full_equiv_px = stats.full_equiv_px.saturating_add(scanout_area);
            if vis.w < self.scanout.w || vis.h < self.scanout.h {
                stats.dirty_flushes += 1;
            }
            blit(r, &vis, &self.scanout, mem, fb, &mut stats);
            self.note_flush(DirtyRect::from_rect(&vis));
            self.dirty = DirtyRect::EMPTY;
            self.force_full_blit = false;
        }
        self.stats = stats;
        RESP_OK_NODATA
    }
}

/// Nearest-neighbour scale (or 1:1 fast-copy) the dirty rectangle `vis` of `scanout` into `vp`
/// on the host framebuffer. Only destination rows and columns inside `vis` are read from guest
/// RAM and written to `fb`; trust border + letterbox bars are painted on full blits (card 34.1).
#[allow(clippy::too_many_arguments)]
fn blit_tiled(
    r: &Resource,
    vis: &Rect,
    scanout: &Rect,
    vp: &ScanoutViewport,
    draw_chrome: bool,
    mem: &dyn GuestMem,
    mut fb: Option<&mut HostFb>,
    stats: &mut Stats,
    damage: &mut Option<Rect>,
) {
    let (sw, sh) = (scanout.w as u64, scanout.h as u64);
    let (vw, vh) = (vp.w as u64, vp.h as u64);
    if sw == 0 || sh == 0 {
        return;
    }
    let (max_w, max_h) = match fb.as_deref() {
        Some(f) => (f.width as u64, f.height as u64),
        None => (u64::MAX, u64::MAX),
    };
    if draw_chrome && let Some(f) = fb.as_deref_mut() {
        draw_border(f, vp);
    }
    // Preserve aspect ratio when a wide scanout (e.g. 1264x752) is blitted into a narrower
    // Split pane (e.g. 600x700) so text and windows never squish horizontally.
    let (fit_y, fit_h) = if sw * vh > sh * vw && sw > 0 {
        let fh = (vw * sh / sw).max(1).min(vh);
        ((vh - fh) / 2, fh)
    } else {
        (0, vh)
    };
    // 1:1 native viewport fast-path (e.g. 1264x752 / 2544x1392 / 3824x2112 Tabbed mode): copy
    // only dirty rect spans, chunking wide rows in `ROW_PX` strips.
    if sw == vw && sh == vh && fit_y == 0 {
        let ox = vis.x.saturating_sub(scanout.x) as u64;
        let oy = vis.y.saturating_sub(scanout.y) as u64;
        let hx0 = vp.x as u64 + ox;
        let hy0 = vp.y as u64 + oy;
        if hx0 >= max_w || hy0 >= max_h {
            return;
        }
        let cols = (vis.w as u64).min(max_w - hx0) as usize;
        let rows = (vis.h as u64).min(max_h - hy0);
        let mut row = [0u8; ROW_PX * 4];
        if draw_chrome {
            // Explicit full repaint (attach / tab switch): the whole span is damage.
            *damage = Some(union_rect(*damage, *vis));
        }
        for ry in 0..rows {
            let mut row_first: Option<usize> = None;
            let mut row_last = 0usize;
            let mut col = 0usize;
            while col < cols {
                let n = (cols - col).min(ROW_PX);
                let buf = &mut row[..n * 4];
                let src = (vis.y as u64 + ry) * r.stride() + (vis.x as u64 + col as u64) * 4;
                if r.read(mem, src, buf).is_none() {
                    col += n;
                    continue;
                }
                let hx = hx0 as usize + col;
                let hy = (hy0 + ry) as usize;
                let mut write_first = 0usize;
                let mut write_last = n - 1;
                if !draw_chrome
                    && let Some(f) = fb.as_deref()
                    && let Some(cur) = f.read_row_for_diff(hx, hy, n * 4)
                {
                    if cur == buf {
                        col += n;
                        continue;
                    }
                    // Record the exact changed span from RAM shadow (zero PCIe VRAM reads) so
                    // only modified pixels are pushed to WC VRAM and reported as damage.
                    let mut first = 0usize;
                    while first < n
                        && cur[first * 4..first * 4 + 4] == buf[first * 4..first * 4 + 4]
                    {
                        first += 1;
                    }
                    let mut last = n - 1;
                    while last > first && cur[last * 4..last * 4 + 4] == buf[last * 4..last * 4 + 4]
                    {
                        last -= 1;
                    }
                    write_first = first;
                    write_last = last;
                    if row_first.is_none() {
                        row_first = Some(col + first);
                    }
                    row_last = col + last;
                }
                let span = &buf[write_first * 4..(write_last + 1) * 4];
                for px in span.chunks_exact(4) {
                    let rgb = u32_at(px, 0) & 0x00FF_FFFF;
                    stats.blit_px += 1;
                    stats.tiled_px += 1;
                    stats.actual_blitted_px += 1;
                    if rgb != 0 {
                        stats.nonzero_px += 1;
                    }
                    stats.checksum = (stats.checksum ^ rgb).wrapping_mul(0x0100_0193);
                }
                if let Some(f) = fb.as_deref_mut() {
                    let _ = f.write_row(hx + write_first, hy, span);
                }
                col += n;
            }
            if let Some(first) = row_first {
                let d = Rect {
                    x: vis.x + first as u32,
                    y: vis.y + ry as u32,
                    w: (row_last - first + 1) as u32,
                    h: 1,
                };
                *damage = Some(union_rect(*damage, d));
            }
        }
        return;
    }

    if draw_chrome
        && fit_y > 0
        && let Some(f) = fb.as_deref_mut()
    {
        let bg = 0x000B_0F17u32.to_le_bytes();
        for dy in (0..fit_y).chain((fit_y + fit_h)..vh) {
            let hy = vp.y as u64 + dy;
            if hy >= max_h {
                break;
            }
            for dx in 0..vw {
                let hx = vp.x as u64 + dx;
                if hx >= max_w {
                    break;
                }
                let _ = f.put_px(hx as usize, hy as usize, bg);
            }
        }
    }

    // Scaled dirty-rect bounds in destination viewport coordinates.
    let vis_y0 = vis.y as u64;
    let vis_y1 = vis_y0 + vis.h as u64;
    let vis_x0 = vis.x as u64;
    let vis_x1 = vis_x0 + vis.w as u64;
    let rel_y0 = vis_y0.saturating_sub(scanout.y as u64);
    let rel_y1 = vis_y1.saturating_sub(scanout.y as u64);
    let dy_start = fit_y + (rel_y0 * fit_h) / sh;
    let dy_end = (fit_y + (rel_y1 * fit_h).div_ceil(sh)).min(fit_y + fit_h);
    let rel_x0 = vis_x0.saturating_sub(scanout.x as u64);
    let rel_x1 = vis_x1.saturating_sub(scanout.x as u64);
    let dx_start = (rel_x0 * vw) / sw;
    let dx_end = (rel_x1 * vw).div_ceil(sw).min(vw);
    let span_cols = vis.w as usize;
    if span_cols == 0 {
        return;
    }
    let mut row = [0u8; ROW_PX * 4];
    for dy in dy_start..dy_end {
        let hy = vp.y as u64 + dy;
        if hy >= max_h {
            break;
        }
        let sy = scanout.y as u64 + (dy - fit_y) * sh / fit_h;
        if sy < vis_y0 || sy >= vis_y1 {
            continue;
        }
        let mut chunk_x0 = u64::MAX;
        let mut chunk_len = 0usize;
        let mut chunk_ok = false;
        for dx in dx_start..dx_end {
            let hx = vp.x as u64 + dx;
            if hx >= max_w {
                break;
            }
            let sxo = dx * sw / vw;
            let sx = scanout.x as u64 + sxo;
            if sx < vis_x0 || sx >= vis_x1 {
                continue;
            }
            if chunk_x0 == u64::MAX || sx < chunk_x0 || sx >= chunk_x0 + chunk_len as u64 {
                chunk_x0 = sx;
                chunk_len = ((vis_x1 - sx) as usize).min(ROW_PX);
                let src = sy * r.stride() + chunk_x0 * 4;
                chunk_ok = r.read(mem, src, &mut row[..chunk_len * 4]).is_some();
            }
            if !chunk_ok {
                continue; // unreadable guest page: skip this strip
            }
            let local_x = (sx - chunk_x0) as usize;
            let rgb = u32_at(&row, local_x * 4) & 0x00FF_FFFF;
            stats.blit_px += 1;
            stats.tiled_px += 1;
            stats.actual_blitted_px += 1;
            if rgb != 0 {
                stats.nonzero_px += 1;
            }
            stats.checksum = (stats.checksum ^ rgb).wrapping_mul(0x0100_0193);
            if let Some(f) = fb.as_deref_mut() {
                let _ = f.put_px(hx as usize, hy as usize, rgb.to_le_bytes());
            }
        }
    }
    // Scaled viewport: the mapping is nearest-neighbour, so report the flush rect as damage
    // (the compositor does not use FOCUS_BLIT_RECT in Split mode).
    *damage = Some(union_rect(*damage, *vis));
}

/// Union `b` into `a` (bounding box) in scanout coordinates.
fn union_rect(a: Option<Rect>, b: Rect) -> Rect {
    match a {
        None => b,
        Some(a) => {
            let x0 = a.x.min(b.x);
            let y0 = a.y.min(b.y);
            let x1 = (a.x as u64 + a.w as u64).max(b.x as u64 + b.w as u64);
            let y1 = (a.y as u64 + a.h as u64).max(b.y as u64 + b.h as u64);
            Rect {
                x: x0,
                y: y0,
                w: (x1 - x0 as u64) as u32,
                h: (y1 - y0 as u64) as u32,
            }
        }
    }
}
fn draw_border(f: &mut HostFb, vp: &ScanoutViewport) {
    let color = (vp.border_argb & 0x00FF_FFFF).to_le_bytes();
    let b = BORDER_PX as i64;
    let x0 = (vp.x as i64 - b).max(0) as usize;
    let y0 = (vp.y as i64 - b).max(0) as usize;
    let x1 = (vp.x as i64 + vp.w as i64 + b).min(f.width as i64) as usize;
    let y1 = (vp.y as i64 + vp.h as i64 + b).min(f.height as i64) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let span_w = x1 - x0;
    let mut strip = [0u8; ROW_PX * 4];
    let fill_n = span_w.min(ROW_PX);
    for px in strip[..fill_n * 4].chunks_exact_mut(4) {
        px.copy_from_slice(&color);
    }
    let vp_x0 = vp.x as usize;
    let vp_x1 = (vp.x as usize).saturating_add(vp.w as usize);
    let vp_y0 = vp.y as usize;
    let vp_y1 = (vp.y as usize).saturating_add(vp.h as usize);
    for y in y0..y1 {
        let inner_row = y >= vp_y0 && y < vp_y1;
        if !inner_row {
            let mut col = 0usize;
            while col < span_w {
                let n = (span_w - col).min(ROW_PX);
                let _ = f.write_row(x0 + col, y, &strip[..n * 4]);
                col += n;
            }
        } else {
            let left_end = vp_x0.min(x1);
            if x0 < left_end {
                let n = (left_end - x0).min(ROW_PX);
                let _ = f.write_row(x0, y, &strip[..n * 4]);
            }
            let right_start = vp_x1.max(x0);
            if right_start < x1 {
                let n = (x1 - right_start).min(ROW_PX);
                let _ = f.write_row(right_start, y, &strip[..n * 4]);
            }
        }
    }
}

/// Copy `vis` (resource coordinates) to the host framebuffer, where the scanout rectangle's
/// origin maps to host (0, 0). Rows/columns outside the host framebuffer are dropped.
fn blit(
    r: &Resource,
    vis: &Rect,
    scanout: &Rect,
    mem: &dyn GuestMem,
    mut fb: Option<&mut HostFb>,
    stats: &mut Stats,
) {
    let hx = vis.x - scanout.x;
    let hy = vis.y - scanout.y;
    let (max_w, max_h) = match fb.as_deref() {
        Some(f) => (f.width, f.height),
        None => (u32::MAX, u32::MAX),
    };
    if hx >= max_w || hy >= max_h {
        return;
    }
    let cols = vis.w.min(max_w - hx) as usize;
    let rows = vis.h.min(max_h - hy);
    let mut row = [0u8; ROW_PX * 4];
    for dy in 0..rows {
        let mut col = 0usize;
        while col < cols {
            let n = (cols - col).min(ROW_PX);
            let src = (vis.y + dy) as u64 * r.stride() + (vis.x as u64 + col as u64) * 4;
            let buf = &mut row[..n * 4];
            if r.read(mem, src, buf).is_none() {
                col += n;
                continue; // unreadable guest page: skip this strip
            }
            for px in buf.chunks_exact(4) {
                let rgb = u32_at(px, 0) & 0x00FF_FFFF;
                stats.blit_px += 1;
                stats.actual_blitted_px += 1;
                if rgb != 0 {
                    stats.nonzero_px += 1;
                }
                stats.checksum = (stats.checksum ^ rgb).wrapping_mul(0x0100_0193);
            }
            if let Some(f) = fb.as_deref_mut() {
                let _ = f.write_row(hx as usize + col, (hy + dy) as usize, buf);
            }
            col += n;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Compositor top status bar (17.2): pure 8x16 bitmap text + bar renderer on the host framebuffer.
// ---------------------------------------------------------------------------------------------

/// Height of the Cyber-Druid top status bar in pixels (`y = 0..32`, card 34.0).
pub const BAR_H: u32 = 32;
/// First row tiled viewports may use; the bar renderer never touches `y >= BAR_H`, and rows
/// `BAR_H..BAR_GUARD_Y` are a gap that stays untouched as well.
pub const BAR_GUARD_Y: u32 = 44;
pub const FONT_W: u32 = 8;
pub const FONT_H: u32 = 16;
/// Trust-domain colours (0x00RRGGBB) of the left / right pane, matching the 16.3 borders.
pub const BAR_LEFT_RGB: u32 = 0x0022_AAFF;
pub const BAR_RIGHT_RGB: u32 = 0x0000_A86B;
const BAR_LEFT_RGB_FOCUS: u32 = 0x0099_DDFF;
const BAR_RIGHT_RGB_FOCUS: u32 = 0x0066_FFB8;
// Cyber-Druid top bar palette (card 34.0).
const BAR_BG: u32 = 0x000B_0F17; // midnight black #0B0F17
const BAR_BADGE_BG: u32 = 0x0014_1B29; // deep slate pill
const BAR_ACTIVE_BG: u32 = 0x001B_2436; // active tab surface
const BAR_TEXT: u32 = 0x00E2_E8F0; // crisp typography #E2E8F0
const BAR_TEXT_DIM: u32 = 0x0064_748B; // muted slate
const BAR_RULE: u32 = 0x001E_293B; // subtle midnight divider
const HUD_CYAN: u32 = 0x0006_B6D4; // cyan #06B6D4
const HUD_GREEN: u32 = 0x0000_FF00; // terminal green #00FF00
const HUD_CRIMSON: u32 = 0x00EF_4444; // crimson #EF4444
const HUD_AMBER: u32 = 0x00F5_9E0B; // amber #F59E0B

/// 8x16 glyphs for ASCII 0x20..=0x7E (one byte per row, MSB = leftmost pixel); IBM VGA ROM
/// shapes as shipped in the console-setup `Lat15-VGA16` font.
#[rustfmt::skip]
static FONT_8X16: [[u8; 16]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x00, 0x00, 0x18, 0x3C, 0x3C, 0x3C, 0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00], // '!'
    [0x00, 0x66, 0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '"'
    [0x00, 0x00, 0x00, 0x6C, 0x6C, 0xFE, 0x6C, 0x6C, 0x6C, 0xFE, 0x6C, 0x6C, 0x00, 0x00, 0x00, 0x00], // '#'
    [0x18, 0x18, 0x7C, 0xC6, 0xC2, 0xC0, 0x7C, 0x06, 0x06, 0x86, 0xC6, 0x7C, 0x18, 0x18, 0x00, 0x00], // '$'
    [0x00, 0x00, 0x00, 0x00, 0xC2, 0xC6, 0x0C, 0x18, 0x30, 0x60, 0xC6, 0x86, 0x00, 0x00, 0x00, 0x00], // '%'
    [0x00, 0x00, 0x38, 0x6C, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00, 0x00], // '&'
    [0x00, 0x30, 0x30, 0x30, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // "'"
    [0x00, 0x00, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00], // '('
    [0x00, 0x00, 0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00], // ')'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '*'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '+'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x18, 0x30, 0x00, 0x00, 0x00], // ','
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFE, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00], // '.'
    [0x00, 0x00, 0x00, 0x00, 0x02, 0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0x80, 0x00, 0x00, 0x00, 0x00], // '/'
    [0x00, 0x00, 0x38, 0x6C, 0xC6, 0xC6, 0xD6, 0xD6, 0xC6, 0xC6, 0x6C, 0x38, 0x00, 0x00, 0x00, 0x00], // '0'
    [0x00, 0x00, 0x18, 0x38, 0x78, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00, 0x00, 0x00, 0x00], // '1'
    [0x00, 0x00, 0x7C, 0xC6, 0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0xC6, 0xFE, 0x00, 0x00, 0x00, 0x00], // '2'
    [0x00, 0x00, 0x7C, 0xC6, 0x06, 0x06, 0x3C, 0x06, 0x06, 0x06, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // '3'
    [0x00, 0x00, 0x0C, 0x1C, 0x3C, 0x6C, 0xCC, 0xFE, 0x0C, 0x0C, 0x0C, 0x1E, 0x00, 0x00, 0x00, 0x00], // '4'
    [0x00, 0x00, 0xFE, 0xC0, 0xC0, 0xC0, 0xFC, 0x06, 0x06, 0x06, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // '5'
    [0x00, 0x00, 0x38, 0x60, 0xC0, 0xC0, 0xFC, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // '6'
    [0x00, 0x00, 0xFE, 0xC6, 0x06, 0x06, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x30, 0x00, 0x00, 0x00, 0x00], // '7'
    [0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // '8'
    [0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0x7E, 0x06, 0x06, 0x06, 0x0C, 0x78, 0x00, 0x00, 0x00, 0x00], // '9'
    [0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00], // ':'
    [0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00], // ';'
    [0x00, 0x00, 0x00, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x00, 0x00, 0x00, 0x00], // '<'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '='
    [0x00, 0x00, 0x00, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x00, 0x00, 0x00, 0x00], // '>'
    [0x00, 0x00, 0x7C, 0xC6, 0xC6, 0x0C, 0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00], // '?'
    [0x00, 0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xDE, 0xDE, 0xDE, 0xDC, 0xC0, 0x7C, 0x00, 0x00, 0x00, 0x00], // '@'
    [0x00, 0x00, 0x10, 0x38, 0x6C, 0xC6, 0xC6, 0xFE, 0xC6, 0xC6, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00], // 'A'
    [0x00, 0x00, 0xFC, 0x66, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x66, 0x66, 0xFC, 0x00, 0x00, 0x00, 0x00], // 'B'
    [0x00, 0x00, 0x3C, 0x66, 0xC2, 0xC0, 0xC0, 0xC0, 0xC0, 0xC2, 0x66, 0x3C, 0x00, 0x00, 0x00, 0x00], // 'C'
    [0x00, 0x00, 0xF8, 0x6C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x6C, 0xF8, 0x00, 0x00, 0x00, 0x00], // 'D'
    [0x00, 0x00, 0xFE, 0x66, 0x62, 0x68, 0x78, 0x68, 0x60, 0x62, 0x66, 0xFE, 0x00, 0x00, 0x00, 0x00], // 'E'
    [0x00, 0x00, 0xFE, 0x66, 0x62, 0x68, 0x78, 0x68, 0x60, 0x60, 0x60, 0xF0, 0x00, 0x00, 0x00, 0x00], // 'F'
    [0x00, 0x00, 0x3C, 0x66, 0xC2, 0xC0, 0xC0, 0xDE, 0xC6, 0xC6, 0x66, 0x3A, 0x00, 0x00, 0x00, 0x00], // 'G'
    [0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xFE, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00], // 'H'
    [0x00, 0x00, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00], // 'I'
    [0x00, 0x00, 0x1E, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0xCC, 0xCC, 0xCC, 0x78, 0x00, 0x00, 0x00, 0x00], // 'J'
    [0x00, 0x00, 0xE6, 0x66, 0x66, 0x6C, 0x78, 0x78, 0x6C, 0x66, 0x66, 0xE6, 0x00, 0x00, 0x00, 0x00], // 'K'
    [0x00, 0x00, 0xF0, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x62, 0x66, 0xFE, 0x00, 0x00, 0x00, 0x00], // 'L'
    [0x00, 0x00, 0xC6, 0xEE, 0xFE, 0xFE, 0xD6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00], // 'M'
    [0x00, 0x00, 0xC6, 0xE6, 0xF6, 0xFE, 0xDE, 0xCE, 0xC6, 0xC6, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00], // 'N'
    [0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // 'O'
    [0x00, 0x00, 0xFC, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x60, 0xF0, 0x00, 0x00, 0x00, 0x00], // 'P'
    [0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xD6, 0xDE, 0x7C, 0x0C, 0x0E, 0x00, 0x00], // 'Q'
    [0x00, 0x00, 0xFC, 0x66, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x66, 0xE6, 0x00, 0x00, 0x00, 0x00], // 'R'
    [0x00, 0x00, 0x7C, 0xC6, 0xC6, 0x60, 0x38, 0x0C, 0x06, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // 'S'
    [0x00, 0x00, 0x7E, 0x7E, 0x5A, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00], // 'T'
    [0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // 'U'
    [0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x6C, 0x38, 0x10, 0x00, 0x00, 0x00, 0x00], // 'V'
    [0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xD6, 0xD6, 0xD6, 0xFE, 0xEE, 0x6C, 0x00, 0x00, 0x00, 0x00], // 'W'
    [0x00, 0x00, 0xC6, 0xC6, 0x6C, 0x7C, 0x38, 0x38, 0x7C, 0x6C, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00], // 'X'
    [0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00], // 'Y'
    [0x00, 0x00, 0xFE, 0xC6, 0x86, 0x0C, 0x18, 0x30, 0x60, 0xC2, 0xC6, 0xFE, 0x00, 0x00, 0x00, 0x00], // 'Z'
    [0x00, 0x00, 0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00, 0x00, 0x00, 0x00], // '['
    [0x00, 0x00, 0x00, 0x80, 0xC0, 0xE0, 0x70, 0x38, 0x1C, 0x0E, 0x06, 0x02, 0x00, 0x00, 0x00, 0x00], // backslash
    [0x00, 0x00, 0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00, 0x00, 0x00, 0x00], // ']'
    [0x10, 0x38, 0x6C, 0xC6, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00], // '_'
    [0x30, 0x30, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '`'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x78, 0x0C, 0x7C, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00, 0x00], // 'a'
    [0x00, 0x00, 0xE0, 0x60, 0x60, 0x78, 0x6C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x00, 0x00, 0x00, 0x00], // 'b'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0xC6, 0xC0, 0xC0, 0xC0, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // 'c'
    [0x00, 0x00, 0x1C, 0x0C, 0x0C, 0x3C, 0x6C, 0xCC, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00, 0x00], // 'd'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0xC6, 0xFE, 0xC0, 0xC0, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // 'e'
    [0x00, 0x00, 0x38, 0x6C, 0x64, 0x60, 0xF0, 0x60, 0x60, 0x60, 0x60, 0xF0, 0x00, 0x00, 0x00, 0x00], // 'f'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x76, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0x7C, 0x0C, 0xCC, 0x78, 0x00], // 'g'
    [0x00, 0x00, 0xE0, 0x60, 0x60, 0x6C, 0x76, 0x66, 0x66, 0x66, 0x66, 0xE6, 0x00, 0x00, 0x00, 0x00], // 'h'
    [0x00, 0x00, 0x18, 0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00], // 'i'
    [0x00, 0x00, 0x06, 0x06, 0x00, 0x0E, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x66, 0x66, 0x3C, 0x00], // 'j'
    [0x00, 0x00, 0xE0, 0x60, 0x60, 0x66, 0x6C, 0x78, 0x78, 0x6C, 0x66, 0xE6, 0x00, 0x00, 0x00, 0x00], // 'k'
    [0x00, 0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00], // 'l'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xEC, 0xFE, 0xD6, 0xD6, 0xD6, 0xD6, 0xC6, 0x00, 0x00, 0x00, 0x00], // 'm'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xDC, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00, 0x00], // 'n'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // 'o'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xDC, 0x66, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0xF0, 0x00], // 'p'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x76, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0x7C, 0x0C, 0x0C, 0x1E, 0x00], // 'q'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xDC, 0x76, 0x66, 0x60, 0x60, 0x60, 0xF0, 0x00, 0x00, 0x00, 0x00], // 'r'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0xC6, 0x60, 0x38, 0x0C, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00], // 's'
    [0x00, 0x00, 0x10, 0x30, 0x30, 0xFC, 0x30, 0x30, 0x30, 0x30, 0x36, 0x1C, 0x00, 0x00, 0x00, 0x00], // 't'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00, 0x00], // 'u'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00, 0x00, 0x00, 0x00], // 'v'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xC6, 0xC6, 0xD6, 0xD6, 0xD6, 0xFE, 0x6C, 0x00, 0x00, 0x00, 0x00], // 'w'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xC6, 0x6C, 0x38, 0x38, 0x38, 0x6C, 0xC6, 0x00, 0x00, 0x00, 0x00], // 'x'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7E, 0x06, 0x0C, 0xF8, 0x00], // 'y'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0xFE, 0xCC, 0x18, 0x30, 0x60, 0xC6, 0xFE, 0x00, 0x00, 0x00, 0x00], // 'z'
    [0x00, 0x00, 0x0E, 0x18, 0x18, 0x18, 0x70, 0x18, 0x18, 0x18, 0x18, 0x0E, 0x00, 0x00, 0x00, 0x00], // '{'
    [0x00, 0x00, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00], // '|'
    [0x00, 0x00, 0x70, 0x18, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x18, 0x18, 0x70, 0x00, 0x00, 0x00, 0x00], // '}'
    [0x00, 0x00, 0x76, 0xDC, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '~'
];

/// The 16 row bitmaps of `c`; bytes outside printable ASCII render as `?`.
pub fn glyph(c: u8) -> &'static [u8; 16] {
    let c = if (0x20..=0x7E).contains(&c) { c } else { b'?' };
    &FONT_8X16[(c - 0x20) as usize]
}

/// What the status bar shows. `focused` is a domain id or `FOCUS_NONE` (`u32::MAX`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarState {
    pub left: Option<u32>,
    pub right: Option<u32>,
    pub focused: u32,
}

/// Clipped pixel sink: every write lands inside `y < BAR_H` and inside the framebuffer.
struct BarPainter<'a, 'b> {
    fb: &'a mut HostFb<'b>,
    written: u32,
}

impl BarPainter<'_, '_> {
    fn put(&mut self, x: u32, y: u32, rgb: u32) {
        if y >= BAR_H || x >= self.fb.width || y >= self.fb.height {
            return;
        }
        if self.fb.put_px(x as usize, y as usize, rgb.to_le_bytes()) && rgb != 0 {
            self.written += 1;
        }
    }

    fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, rgb: u32) {
        let x_end = x.saturating_add(w).min(self.fb.width);
        let y_end = y.saturating_add(h).min(BAR_H).min(self.fb.height);
        if x >= x_end || y >= y_end {
            return;
        }
        let px_bytes = rgb.to_le_bytes();
        let row_px = (x_end - x) as usize;
        let mut strip = [0u8; ROW_PX * 4];
        let fill_n = row_px.min(ROW_PX);
        for px in strip[..fill_n * 4].chunks_exact_mut(4) {
            px.copy_from_slice(&px_bytes);
        }
        for yy in y..y_end {
            let mut col = 0usize;
            while col < row_px {
                let n = (row_px - col).min(ROW_PX);
                if self
                    .fb
                    .write_row(x as usize + col, yy as usize, &strip[..n * 4])
                    && rgb != 0
                {
                    self.written = self.written.saturating_add(n as u32);
                }
                col += n;
            }
        }
    }

    fn outline(&mut self, x: u32, y: u32, w: u32, h: u32, t: u32, rgb: u32) {
        self.rect(x, y, w, t, rgb);
        self.rect(x, y + h - t, w, t, rgb);
        self.rect(x, y, t, h, rgb);
        self.rect(x + w - t, y, t, h, rgb);
    }

    /// Draw `text` with its top-left at `(x, y)`; returns the x just past the last glyph.
    fn text(&mut self, x: u32, y: u32, text: &[u8], rgb: u32) -> u32 {
        let mut cx = x;
        for &c in text {
            for (row, bits) in glyph(c).iter().enumerate() {
                for col in 0..FONT_W {
                    if bits & (0x80 >> col) != 0 {
                        self.put(cx + col, y + row as u32, rgb);
                    }
                }
            }
            cx += FONT_W;
        }
        cx
    }
}

/// Fixed-capacity text buffer (the bar is rendered without a heap in the hypervisor path).
struct Line {
    buf: [u8; 32],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Self {
            buf: [0; 32],
            len: 0,
        }
    }

    fn s(&mut self, s: &[u8]) {
        for &b in s {
            if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
    }

    fn num(&mut self, mut n: u32) {
        let mut d = [0u8; 10];
        let mut i = d.len();
        loop {
            i -= 1;
            d[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.s(&d[i..]);
    }

    fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// Render the top status bar into rows `0..BAR_H` of `fb` and return how many non-zero pixels
/// were written. Rows `>= BAR_H` are never touched. Layout: `HVOS DESKTOP` header, then one
/// badge per pane (`[F1] d2: left`) with a trust-domain swatch; the focused badge gets a bright
/// outline, a brighter swatch and white text.
pub fn render_status_bar(fb: &mut HostFb, st: &BarState) -> u32 {
    render_status_bar_with_clip(fb, st, None, (None, None))
}

/// Render the top status bar, optionally showing trust-zone labels (`[WORK]` / `[VAULT]`) and a
/// `[CLIP: <ZONE> <N>B]` badge on the right when `dom0`'s global staging clipboard holds data
/// (`src_id` is a trust-zone code `0..=3`; `>= 4` renders as a legacy `dom<id>`).
pub fn render_status_bar_with_clip(
    fb: &mut HostFb,
    st: &BarState,
    clip: Option<(u32, u32)>,
    zones: (Option<&[u8]>, Option<&[u8]>),
) -> u32 {
    let width = fb.width;
    let mut p = BarPainter { fb, written: 0 };
    p.rect(0, 0, width, BAR_H, BAR_BG);
    p.rect(0, BAR_H - 1, width, 1, BAR_RULE);
    p.text(12, 8, b"HVOS DESKTOP", HUD_GREEN);
    let slots = [
        (
            st.left,
            300u32,
            b"[F1] d".as_slice(),
            zones.0.unwrap_or(b": left"),
            BAR_LEFT_RGB,
            BAR_LEFT_RGB_FOCUS,
        ),
        (
            st.right,
            660,
            b"[F2] d",
            zones.1.unwrap_or(b": right"),
            BAR_RIGHT_RGB,
            BAR_RIGHT_RGB_FOCUS,
        ),
    ];
    for (id, x, pre, post, rgb, rgb_focus) in slots {
        let Some(id) = id else { continue };
        let focused = st.focused == id;
        let mut l = Line::new();
        l.s(pre);
        l.num(id);
        l.s(post);
        let w = 8 + 16 + 8 + l.len as u32 * FONT_W + 8;
        p.rect(x, 3, w, 26, BAR_BADGE_BG);
        p.rect(x + 8, 8, 16, 16, if focused { rgb_focus } else { rgb });
        p.text(
            x + 32,
            8,
            l.bytes(),
            if focused { BAR_TEXT } else { BAR_TEXT_DIM },
        );
        if focused {
            p.outline(x, 3, w, 26, 2, rgb_focus);
        }
    }
    if let Some((src_id, bytes)) = clip
        && bytes > 0
    {
        let mut l = Line::new();
        l.s(b"[CLIP: ");
        match trust_zone_label(src_id) {
            Some(z) => l.s(z),
            None => {
                l.s(b"dom");
                l.num(src_id);
            }
        }
        l.s(b" ");
        l.num(bytes);
        l.s(b"B]");
        let w = 16 + l.len as u32 * FONT_W;
        let x = width.saturating_sub(w + 12);
        p.rect(x, 3, w, 26, BAR_BADGE_BG);
        p.text(x + 8, 8, l.bytes(), BAR_TEXT);
        p.outline(x, 3, w, 26, 2, HUD_AMBER);
    }
    p.written
}

/// Map a clip `src_id` to its trust-zone badge label. `0..=3` are the `hv_abi::TrustZone` codes
/// (`WORK`/`VAULT`/`DISP`/`DEV`); anything `>= 4` is a legacy raw domain id (returns `None`, so
/// the caller renders `dom<id>`).
pub const fn trust_zone_label(src_id: u32) -> Option<&'static [u8]> {
    match src_id {
        0 => Some(b"WORK"),
        1 => Some(b"VAULT"),
        2 => Some(b"DISP"),
        3 => Some(b"DEV"),
        _ => None,
    }
}

/// Live right-aligned telemetry HUD state for the Cyber-Druid top bar (card 34.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudTelemetry {
    pub active_vcpus: u8,
    pub free_ram_mib: u16,
    pub audio_on: bool,
}

/// One browser-style tab pill in the top bar (card 28.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabPill<'a> {
    pub dom_id: u32,
    pub label: &'a [u8],
    pub accent_rgb: u32,
    pub is_disposable: bool,
}

pub use crate::topbar::{
    CompBadges, TOPBAR_MAX_HITBOXES, TopBarHit, TopBarHitbox, TopBarHudSpec, TopBarTab,
    compute_topbar_hitboxes, format_comp_badges, hit_test_topbar,
};

/// State of the Cyber-Druid multi-tab top bar (cards 28.0 / 34.0 / 45.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabBarState<'a> {
    pub tabs: &'a [TabPill<'a>],
    pub active_idx: Option<usize>,
    pub split_mode: bool,
    pub hud: Option<HudTelemetry>,
    pub comp: Option<CompBadges>,
}

/// Render the Cyber-Druid multi-tab top bar (`HVOS [1: GUI] [2: VAULT] [+ TAB] [TAB|SPLIT] ...
/// vCPU:2 | RAM:1448MiB | SND:ON`) into rows `0..BAR_H` (32 px) of `fb`, highlighting the active
/// tab with a crisp 2 px trust-zone focus outline. Rows `>= BAR_H` are never touched.
/// Returns the number of non-zero pixels written.
pub fn render_status_bar_tabs(fb: &mut HostFb, st: &TabBarState, clip: Option<(u32, u32)>) -> u32 {
    let width = fb.width;
    let mut p = BarPainter { fb, written: 0 };
    p.rect(0, 0, width, BAR_H, BAR_BG);
    p.rect(0, BAR_H - 1, width, 1, BAR_RULE);
    let mut x = p.text(10, 8, b"HVOS", HUD_GREEN) + 12;

    for (i, tab) in st.tabs.iter().enumerate() {
        let active = st.active_idx == Some(i);
        let mut l = Line::new();
        l.s(b"[");
        l.num((i + 1) as u32);
        l.s(b": ");
        if tab.label.is_empty() {
            l.s(b"d");
            l.num(tab.dom_id);
        } else {
            l.s(tab.label);
        }
        if tab.is_disposable {
            l.s(b"*");
        }
        l.s(b"]");
        let w = 6 + 10 + 6 + l.len as u32 * FONT_W + 6;
        let bg = if active { BAR_ACTIVE_BG } else { BAR_BADGE_BG };
        let swatch = if active {
            tab.accent_rgb
        } else {
            (tab.accent_rgb >> 1) & 0x007F_7F7F
        };
        p.rect(x, 3, w, 26, bg);
        p.rect(x + 6, 8, 10, 16, swatch);
        p.text(
            x + 22,
            8,
            l.bytes(),
            if active { BAR_TEXT } else { BAR_TEXT_DIM },
        );
        if active {
            p.outline(x, 3, w, 26, 2, tab.accent_rgb);
        }
        x = x.saturating_add(w + 6);
    }

    // [+ TAB] launcher button pill (card 34.0).
    let add_text: &[u8] = b"[+ TAB]";
    let aw = 12 + add_text.len() as u32 * FONT_W;
    p.rect(x, 3, aw, 26, BAR_BADGE_BG);
    p.text(x + 6, 8, add_text, HUD_GREEN);
    p.outline(x, 3, aw, 26, 1, HUD_CYAN);
    x = x.saturating_add(aw + 6);

    // [+ DEB] quick debian-13 AppVM launcher pill (card 45.2).
    if st.comp.is_some() {
        let deb_text: &[u8] = b"[+ DEB]";
        let dw = 12 + deb_text.len() as u32 * FONT_W;
        p.rect(x, 3, dw, 26, BAR_BADGE_BG);
        p.text(x + 6, 8, deb_text, HUD_CYAN);
        p.outline(x, 3, dw, 26, 1, HUD_CYAN);
        x = x.saturating_add(dw + 6);
    }

    // Layout mode badge: [SPLIT] or [TAB].
    let mode_text: &[u8] = if st.split_mode { b"[SPLIT]" } else { b"[TAB]" };
    let mode_accent = if st.split_mode { HUD_GREEN } else { HUD_CYAN };
    let mw = 12 + mode_text.len() as u32 * FONT_W;
    p.rect(x, 3, mw, 26, BAR_BADGE_BG);
    p.text(x + 6, 8, mode_text, BAR_TEXT);
    p.outline(x, 3, mw, 26, 2, mode_accent);
    let left_end = x.saturating_add(mw);

    // Right-aligned live telemetry HUD (never collides with left-side tab pills).
    let mut right_edge = width.saturating_sub(10);
    if let Some(hud) = st.hud {
        let mut s_vcpu = Line::new();
        s_vcpu.s(b"vCPU:");
        s_vcpu.num(u32::from(hud.active_vcpus));
        let mut s_ram = Line::new();
        s_ram.s(b"RAM:");
        s_ram.num(u32::from(hud.free_ram_mib));
        s_ram.s(b"MiB");
        let s_snd: &[u8] = if hud.audio_on { b"SND:ON" } else { b"SND:MUTE" };
        let sep: &[u8] = b" | ";
        let total_chars = s_vcpu.len + sep.len() + s_ram.len + sep.len() + s_snd.len();
        let hw = 16 + total_chars as u32 * FONT_W;
        let hx = right_edge.saturating_sub(hw);
        if hx > left_end.saturating_add(6) {
            p.rect(hx, 3, hw, 26, BAR_BADGE_BG);
            p.outline(hx, 3, hw, 26, 1, HUD_CYAN);
            let mut tx = hx + 8;
            tx = p.text(tx, 8, s_vcpu.bytes(), HUD_CYAN);
            tx = p.text(tx, 8, sep, BAR_TEXT_DIM);
            tx = p.text(tx, 8, s_ram.bytes(), BAR_TEXT);
            tx = p.text(tx, 8, sep, BAR_TEXT_DIM);
            let snd_color = if hud.audio_on { HUD_GREEN } else { HUD_CRIMSON };
            let _ = p.text(tx, 8, s_snd, snd_color);
            right_edge = hx.saturating_sub(8);
        }
    }

    // Live compartment status pill (card 45.2: NET / FW / VPN / USB / CRYPT).
    if let Some(comp) = st.comp {
        let s_net: &[u8] = if comp.net_up { b"NET:UP" } else { b"NET:DN" };
        let s_fw: &[u8] = if comp.fw_up { b"FW:ON" } else { b"FW:OFF" };
        let s_vpn: &[u8] = if comp.vpn_up { b"VPN:UP" } else { b"VPN:DN" };
        let s_usb: &[u8] = if comp.usb_attached {
            b"USB:ON"
        } else {
            b"USB:OFF"
        };
        let s_crypt: &[u8] = if comp.crypt_open {
            b"CRYPT:OPEN"
        } else {
            b"CRYPT:LOCK"
        };
        let total_chars =
            s_net.len() + 1 + s_fw.len() + 1 + s_vpn.len() + 1 + s_usb.len() + 1 + s_crypt.len();
        let cw = 12 + total_chars as u32 * FONT_W;
        let cx = right_edge.saturating_sub(cw);
        if cx > left_end.saturating_add(6) {
            p.rect(cx, 3, cw, 26, BAR_BADGE_BG);
            p.outline(cx, 3, cw, 26, 1, HUD_CYAN);
            let mut tx = cx + 6;
            tx = p.text(
                tx,
                8,
                s_net,
                if comp.net_up { HUD_GREEN } else { BAR_TEXT_DIM },
            ) + FONT_W;
            tx = p.text(
                tx,
                8,
                s_fw,
                if comp.fw_up { HUD_CYAN } else { BAR_TEXT_DIM },
            ) + FONT_W;
            tx = p.text(
                tx,
                8,
                s_vpn,
                if comp.vpn_up { HUD_GREEN } else { HUD_AMBER },
            ) + FONT_W;
            tx = p.text(
                tx,
                8,
                s_usb,
                if comp.usb_attached {
                    HUD_CYAN
                } else {
                    BAR_TEXT_DIM
                },
            ) + FONT_W;
            let _ = p.text(
                tx,
                8,
                s_crypt,
                if comp.crypt_open {
                    HUD_GREEN
                } else {
                    HUD_CRIMSON
                },
            );
            right_edge = cx.saturating_sub(8);
        }
    }

    // Card 38.3 / Batch 53: clipboard indicator badge (`[CLIP: <ZONE> <N>B]` or `[CLIP: CLEARED]`),
    // never showing clipboard contents.
    if let Some((src_id, bytes)) = clip {
        if bytes > 0 {
            let mut l = Line::new();
            l.s(b"[CLIP: ");
            match trust_zone_label(src_id) {
                Some(z) => l.s(z),
                None => {
                    l.s(b"dom");
                    l.num(src_id);
                }
            }
            l.s(b" ");
            l.num(bytes);
            l.s(b"B]");
            let w = 12 + l.len as u32 * FONT_W;
            let cx = right_edge.saturating_sub(w);
            if cx > left_end.saturating_add(6) {
                p.rect(cx, 3, w, 26, BAR_BADGE_BG);
                p.text(cx + 6, 8, l.bytes(), BAR_TEXT);
                p.outline(cx, 3, w, 26, 2, HUD_AMBER);
                right_edge = cx.saturating_sub(8);
            }
        } else if src_id == 0xFFFF_FFFF {
            const CLEARED: &[u8] = b"[CLIP: CLEARED]";
            let w = 12 + CLEARED.len() as u32 * FONT_W;
            let cx = right_edge.saturating_sub(w);
            if cx > left_end.saturating_add(6) {
                p.rect(cx, 3, w, 26, BAR_BADGE_BG);
                p.text(cx + 6, 8, CLEARED, BAR_TEXT);
                p.outline(cx, 3, w, 26, 2, HUD_GREEN);
                right_edge = cx.saturating_sub(8);
            }
        }
    }

    // Card 38.3 / Batch 53: compact hotkey hints, right-aligned to the left of the telemetry/CLIP badges.
    // Deliberately short so they coexist with the telemetry HUD and clipboard badge on 1280px.
    const HINTS: &[u8] = b"Ctrl+1..3 | Ctrl+Shift+D | Ctrl+Shift+C/V/X | Ctrl+Shift+Q";
    let hint_w = 12 + HINTS.len() as u32 * FONT_W;
    let hint_x = right_edge.saturating_sub(hint_w);
    if hint_x > left_end.saturating_add(6) {
        p.text(hint_x + 6, 8, HINTS, BAR_TEXT_DIM);
    }
    p.written
}

/// Render a `dom0` boot-splash message inside the rectangle `(x, y, w, h)` of the host
/// framebuffer (card 38.3): draws `Booting [<label>] desktop...` centered so the user never
/// stares at a blank pane while a tab's guest (e.g. Xorg/Openbox) is still initializing and has
/// not issued a single GPU scanout flush. When `halted` is set (card 38.4), it instead draws
/// `[<label>] domain halted (check serial log)` so a tab whose guest died/flushed nothing before
/// exiting never leaves a stale "Booting ..." on screen. Returns the number of non-zero pixels
/// written.
pub fn render_boot_splash(
    fb: &mut HostFb,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    label: &[u8],
    halted: bool,
) -> u32 {
    struct SplashPainter<'a, 'b> {
        fb: &'a mut HostFb<'b>,
        written: u32,
    }
    impl SplashPainter<'_, '_> {
        fn put(&mut self, x: u32, y: u32, rgb: u32) {
            if x >= self.fb.width || y >= self.fb.height {
                return;
            }
            if self.fb.put_px(x as usize, y as usize, rgb.to_le_bytes()) && rgb != 0 {
                self.written += 1;
            }
        }
        fn text(&mut self, x: u32, y: u32, s: &[u8], rgb: u32) -> u32 {
            let mut cx = x;
            for &c in s {
                for (row, bits) in glyph(c).iter().enumerate() {
                    for col in 0..FONT_W {
                        if bits & (0x80 >> col) != 0 {
                            self.put(cx + col, y + row as u32, rgb);
                        }
                    }
                }
                cx = cx.saturating_add(FONT_W);
            }
            cx
        }
    }
    let mut msg = [0u8; 48];
    let mut n = 0usize;
    if halted {
        for &b in b"["
            .iter()
            .chain(label.iter())
            .chain(b"] domain halted (check serial log)".iter())
        {
            if n < msg.len() {
                msg[n] = b;
                n += 1;
            }
        }
    } else {
        for &b in b"Booting ["
            .iter()
            .chain(label.iter())
            .chain(b"] desktop...".iter())
        {
            if n < msg.len() {
                msg[n] = b;
                n += 1;
            }
        }
    }
    let msg = &msg[..n];
    let msg_w = msg.len() as u32 * FONT_W;
    let msg_h = FONT_H;
    let cx = x.saturating_add(w.saturating_sub(msg_w) / 2);
    let cy = y.saturating_add(h.saturating_sub(msg_h) / 2);
    let mut p = SplashPainter { fb, written: 0 };
    p.text(cx, cy, msg, HUD_CYAN);
    p.written
}

/// Centered Cyber-Druid `[+ TAB]` launcher modal bounding box `(x, y, w, h)` (card 34.2).
pub const fn launcher_modal_rect(fb_w: u32, fb_h: u32) -> (u32, u32, u32, u32) {
    let w = 420u32;
    let h = 232u32;
    let x = fb_w.saturating_sub(w) / 2;
    let y = fb_h.saturating_sub(h) / 2;
    (x, y, w, h)
}

/// Hit-test a pointer coordinate `(mx, my)` against the 4 selectable rows of the centered
/// `[+ TAB]` launcher modal (`Some(0..=3)` on hit, `None` otherwise, card 34.2).
pub const fn launcher_row_at(fb_w: u32, fb_h: u32, mx: u32, my: u32) -> Option<usize> {
    let (x, y, w, _h) = launcher_modal_rect(fb_w, fb_h);
    if mx < x + 16 || mx >= x + w - 16 {
        return None;
    }
    let rows_y0 = y + 52;
    if my < rows_y0 {
        return None;
    }
    let idx = (my - rows_y0) / 36;
    if idx < 4 && (my - rows_y0) % 36 < 30 {
        Some(idx as usize)
    } else {
        None
    }
}

/// Render the centered Cyber-Druid `[+ TAB]` launcher modal overlay into `fb` (card 34.2).
/// Returns the number of non-zero pixels written.
pub fn render_tab_launcher(fb: &mut HostFb, selected: Option<usize>) -> u32 {
    struct ModalPainter<'a, 'b> {
        fb: &'a mut HostFb<'b>,
        written: u32,
    }
    impl ModalPainter<'_, '_> {
        fn put(&mut self, x: u32, y: u32, rgb: u32) {
            if x >= self.fb.width || y >= self.fb.height {
                return;
            }
            if self.fb.put_px(x as usize, y as usize, rgb.to_le_bytes()) && rgb != 0 {
                self.written += 1;
            }
        }
        fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, rgb: u32) {
            let x_end = x.saturating_add(w).min(self.fb.width);
            let y_end = y.saturating_add(h).min(self.fb.height);
            if x >= x_end || y >= y_end {
                return;
            }
            let px_bytes = rgb.to_le_bytes();
            let row_px = (x_end - x) as usize;
            let mut strip = [0u8; ROW_PX * 4];
            let fill_n = row_px.min(ROW_PX);
            for px in strip[..fill_n * 4].chunks_exact_mut(4) {
                px.copy_from_slice(&px_bytes);
            }
            for yy in y..y_end {
                let mut col = 0usize;
                while col < row_px {
                    let n = (row_px - col).min(ROW_PX);
                    if self
                        .fb
                        .write_row(x as usize + col, yy as usize, &strip[..n * 4])
                        && rgb != 0
                    {
                        self.written = self.written.saturating_add(n as u32);
                    }
                    col += n;
                }
            }
        }
        fn outline(&mut self, x: u32, y: u32, w: u32, h: u32, t: u32, rgb: u32) {
            self.rect(x, y, w, t, rgb);
            self.rect(x, y.saturating_add(h).saturating_sub(t), w, t, rgb);
            self.rect(x, y, t, h, rgb);
            self.rect(x.saturating_add(w).saturating_sub(t), y, t, h, rgb);
        }
        fn text(&mut self, x: u32, y: u32, s: &[u8], rgb: u32) {
            let mut cx = x;
            for &c in s {
                for (row, bits) in glyph(c).iter().enumerate() {
                    for col in 0..FONT_W {
                        if bits & (0x80 >> col) != 0 {
                            self.put(cx + col, y + row as u32, rgb);
                        }
                    }
                }
                cx = cx.saturating_add(FONT_W);
            }
        }
    }

    let (mx, my, mw, mh) = launcher_modal_rect(fb.width, fb.height);
    let mut p = ModalPainter { fb, written: 0 };
    // Midnight modal panel with #00FF00 outer border and #06B6D4 header divider.
    p.rect(mx, my, mw, mh, BAR_BG);
    p.outline(mx, my, mw, mh, 2, HUD_GREEN);
    p.outline(mx + 2, my + 2, mw - 4, mh - 4, 1, HUD_CYAN);
    p.text(mx + 20, my + 16, b"HVOS // NEW TAB LAUNCHER", HUD_GREEN);
    p.rect(mx + 16, my + 40, mw - 32, 1, HUD_CYAN);

    const ITEMS: [(&[u8], u32); 4] = [
        (b"[1] Work (CLI)", HUD_GREEN),
        (b"[2] Vault (Air-Gapped)", HUD_CRIMSON),
        (b"[3] Gui (X11 Desktop)", HUD_CYAN),
        (b"[4] Disp (Openbox Desktop)", HUD_AMBER),
    ];
    for (i, (label, accent)) in ITEMS.iter().enumerate() {
        let ry = my + 52 + (i as u32) * 36;
        let is_sel = selected == Some(i);
        p.rect(
            mx + 16,
            ry,
            mw - 32,
            30,
            if is_sel { BAR_ACTIVE_BG } else { BAR_BADGE_BG },
        );
        p.rect(mx + 24, ry + 7, 10, 16, *accent);
        p.text(
            mx + 42,
            ry + 7,
            label,
            if is_sel { BAR_TEXT } else { BAR_TEXT_DIM },
        );
        if is_sel {
            p.outline(mx + 16, ry, mw - 32, 30, 2, *accent);
        }
    }
    p.text(
        mx + 20,
        my + mh - 28,
        b"[1-4] Launch   [Esc] Cancel",
        BAR_TEXT_DIM,
    );
    p.written
}

/// Allocation-free GOP framebuffer painter for early boot diagnostics and panic banners (Batch 51).
struct GopPainter<'a, 'b> {
    fb: &'a mut HostFb<'b>,
    written: u32,
}

impl GopPainter<'_, '_> {
    #[inline]
    fn put(&mut self, x: u32, y: u32, rgb: u32) {
        if x >= self.fb.width || y >= self.fb.height {
            return;
        }
        if self.fb.put_px(x as usize, y as usize, rgb.to_le_bytes()) && rgb != 0 {
            self.written = self.written.saturating_add(1);
        }
    }

    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, rgb: u32) {
        let y_end = y.saturating_add(h).min(self.fb.height);
        let x_end = x.saturating_add(w).min(self.fb.width);
        if x >= x_end || y >= y_end {
            return;
        }
        let px_bytes = rgb.to_le_bytes();
        let row_px = (x_end - x) as usize;
        let mut strip = [0u8; ROW_PX * 4];
        let fill_n = row_px.min(ROW_PX);
        for px in strip[..fill_n * 4].chunks_exact_mut(4) {
            px.copy_from_slice(&px_bytes);
        }
        for yy in y..y_end {
            let mut col = 0usize;
            while col < row_px {
                let n = (row_px - col).min(ROW_PX);
                if self
                    .fb
                    .write_row(x as usize + col, yy as usize, &strip[..n * 4])
                    && rgb != 0
                {
                    self.written = self.written.saturating_add(n as u32);
                }
                col += n;
            }
        }
    }

    fn draw_char(&mut self, x: u32, y: u32, ch: u8, fg: u32, bg: u32) {
        let bits_arr = glyph(ch);
        for (row, &bits) in bits_arr.iter().enumerate() {
            let py = y.saturating_add(row as u32);
            if py >= self.fb.height {
                break;
            }
            for col in 0..FONT_W {
                let px = x.saturating_add(col);
                if px >= self.fb.width {
                    break;
                }
                let rgb = if bits & (0x80 >> col) != 0 { fg } else { bg };
                self.put(px, py, rgb);
            }
        }
    }

    /// Draw wrapped text starting at `(margin_x, start_y)`, honoring `\n`, returning the next `y`.
    fn draw_wrapped(
        &mut self,
        margin_x: u32,
        mut y: u32,
        line_h: u32,
        max_y: u32,
        text: &[u8],
        fg: u32,
        bg: u32,
    ) -> u32 {
        let usable_w = self.fb.width.saturating_sub(margin_x.saturating_mul(2));
        let max_cols = (usable_w / FONT_W).max(1);
        let mut col = 0u32;
        for &b in text {
            if y.saturating_add(FONT_H) > max_y {
                break;
            }
            if b == b'\r' {
                continue;
            }
            if b == b'\n' {
                col = 0;
                y = y.saturating_add(line_h);
                continue;
            }
            if col >= max_cols {
                col = 0;
                y = y.saturating_add(line_h);
                if y.saturating_add(FONT_H) > max_y {
                    break;
                }
            }
            let ch = if (0x20..=0x7E).contains(&b) { b } else { b'?' };
            self.draw_char(margin_x + col * FONT_W, y, ch, fg, bg);
            col += 1;
        }
        if col > 0 {
            y = y.saturating_add(line_h);
        }
        y
    }
}

/// High-contrast `#![no_std]` allocation-free kernel panic banner rendered directly onto the
/// Limine GOP framebuffer (Batch 51) so panics before `dom0` launches are readable without serial.
///
/// Returns the number of non-zero pixels painted.
pub fn render_panic_banner(
    fb: &mut HostFb,
    title: &str,
    location: Option<&str>,
    message: &str,
    footer: &str,
) -> u32 {
    const HDR_BG: u32 = 0x008B_0000; // dark crimson header
    const BODY_BG: u32 = 0x0014_141C; // high-contrast dark slate body
    const BORDER: u32 = 0x00EF_4444; // bright red separator
    const TEXT_WHITE: u32 = 0x00FF_FFFF;
    const TEXT_YELLOW: u32 = 0x00FA_CC15;
    const TEXT_MUTED: u32 = 0x00CB_D5E1;

    if fb.width < FONT_W * 8 || fb.height < FONT_H * 4 {
        return 0;
    }
    let mut p = GopPainter { fb, written: 0 };
    let hdr_h = 40u32.min(p.fb.height / 4).max(FONT_H + 8);
    let fb_w = p.fb.width;
    let fb_h = p.fb.height;

    p.fill_rect(0, 0, fb_w, hdr_h, HDR_BG);
    p.fill_rect(0, hdr_h, fb_w, 3, BORDER);
    p.fill_rect(0, hdr_h + 3, fb_w, fb_h.saturating_sub(hdr_h + 3), BODY_BG);

    let title_y = hdr_h.saturating_sub(FONT_H) / 2;
    p.draw_wrapped(
        16,
        title_y,
        FONT_H + 2,
        hdr_h,
        title.as_bytes(),
        TEXT_WHITE,
        HDR_BG,
    );

    let mut y = hdr_h.saturating_add(16);
    let body_max_y = fb_h.saturating_sub(FONT_H + 24);
    if let Some(loc) = location {
        y = p.draw_wrapped(
            16,
            y,
            FONT_H + 4,
            body_max_y,
            loc.as_bytes(),
            TEXT_YELLOW,
            BODY_BG,
        );
        y = y.saturating_add(6);
    }
    let _ = p.draw_wrapped(
        16,
        y,
        FONT_H + 4,
        body_max_y,
        message.as_bytes(),
        TEXT_WHITE,
        BODY_BG,
    );

    if fb_h >= hdr_h + FONT_H * 3 {
        let foot_y = fb_h.saturating_sub(FONT_H + 10);
        p.fill_rect(0, foot_y.saturating_sub(6), fb_w, 1, BORDER);
        p.draw_wrapped(
            16,
            foot_y,
            FONT_H + 2,
            fb_h,
            footer.as_bytes(),
            TEXT_MUTED,
            BODY_BG,
        );
    }
    p.written
}

/// Maximum character columns buffered by [`EarlyFbConsole`] (160 cols = 1280 px at 8 px/glyph).
pub const EARLY_CON_MAX_COLS: usize = 160;
/// Maximum text rows buffered by [`EarlyFbConsole`] (64 rows = 1280 px at 20 px/row).
pub const EARLY_CON_MAX_ROWS: usize = 64;

/// Allocation-free, `#![no_std]` scrolling GOP text console that mirrors early boot diagnostics
/// (`[hvos]`, `[sec]`, `[smp]`, `[nvme]`, `[xhci]`) and `dom0>` (`Hc::ConsoleWrite`) onto the
/// Limine framebuffer below the top status bar whenever no graphical guest owns the display.
///
/// Backed by a small RAM character grid so scrolling and full repaints (after leaving a graphical
/// desktop session) are strictly write-only to the GOP framebuffer (zero VRAM reads).
pub struct EarlyFbConsole {
    cells: [[u8; EARLY_CON_MAX_COLS]; EARLY_CON_MAX_ROWS],
    row_len: [u16; EARLY_CON_MAX_ROWS],
    drawn_len: [u16; EARLY_CON_MAX_ROWS],
    row_fg: [u32; EARLY_CON_MAX_ROWS],
    row: usize,
    col: usize,
    drawn_cursor: Option<(usize, usize)>,
    header_drawn: bool,
    needs_full_repaint: bool,
    scroll_count: u32,
}

impl EarlyFbConsole {
    const BG: u32 = 0x000D_1117;
    const HDR_BG: u32 = 0x0016_2133;
    const HDR_FG: u32 = 0x0038_BDF8;
    const CURSOR_FG: u32 = 0x0038_BDF8;
    const MARGIN_X: u32 = 12;
    const LINE_H: u32 = FONT_H + 4;
    const HDR_H: u32 = Self::LINE_H + 4;
    const BODY_TOP: u32 = BAR_H + Self::HDR_H + 6;
    const BOTTOM_PAD: u32 = 8;

    pub const fn new() -> Self {
        Self {
            cells: [[0u8; EARLY_CON_MAX_COLS]; EARLY_CON_MAX_ROWS],
            row_len: [0u16; EARLY_CON_MAX_ROWS],
            drawn_len: [0u16; EARLY_CON_MAX_ROWS],
            row_fg: [0u32; EARLY_CON_MAX_ROWS],
            row: 0,
            col: 0,
            drawn_cursor: None,
            header_drawn: false,
            needs_full_repaint: false,
            scroll_count: 0,
        }
    }

    /// Mark the framebuffer contents stale (e.g. after a graphical guest or compositor owned the
    /// screen) so the next console write cleanly redraws the background, header, and buffered rows.
    pub fn invalidate(&mut self) {
        self.needs_full_repaint = true;
        self.drawn_cursor = None;
    }

    /// Current cursor `(row, col)` in text cell coordinates.
    pub const fn cursor_pos(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// Number of upward scroll steps performed so far.
    pub const fn scroll_count(&self) -> u32 {
        self.scroll_count
    }

    /// Active text bytes stored on `row` (up to its current length).
    pub fn row_text(&self, row: usize) -> &[u8] {
        if row >= EARLY_CON_MAX_ROWS {
            return &[];
        }
        let len = (self.row_len[row] as usize).min(EARLY_CON_MAX_COLS);
        &self.cells[row][..len]
    }

    /// Force a full repaint of the buffered console onto `fb`. Returns non-zero pixels painted.
    pub fn repaint(&mut self, fb: &mut HostFb) -> u32 {
        self.invalidate();
        self.write_bytes(fb, b"", 0x00E2_E8F0)
    }

    /// Append one diagnostic line (terminated with a newline) to the GOP console. If the cursor is
    /// mid-line (e.g. after a `dom0> ` prompt), advances to a fresh line first.
    pub fn write_line(&mut self, fb: &mut HostFb, line: &str, fg: u32) -> u32 {
        let Some((vis_cols, vis_rows)) = Self::geometry(fb) else {
            return 0;
        };
        if self.row >= vis_rows {
            self.row = vis_rows - 1;
        }
        let mut dirty_min_col = [u16::MAX; EARLY_CON_MAX_ROWS];
        let mut scrolled = false;
        if self.col > 0 {
            self.advance_line(vis_rows, fg, &mut scrolled);
        }
        self.feed_bytes(
            line.as_bytes(),
            fg,
            vis_cols,
            vis_rows,
            &mut dirty_min_col,
            &mut scrolled,
        );
        self.advance_line(vis_rows, fg, &mut scrolled);
        self.flush_to_fb(fb, vis_cols, vis_rows, &dirty_min_col, scrolled)
    }

    /// Stream console bytes (`\r`, `\n`, `\x08`, `\t`, printable ASCII) to the GOP console,
    /// scrolling upward smoothly when full. Returns non-zero pixels painted.
    pub fn write_bytes(&mut self, fb: &mut HostFb, bytes: &[u8], fg: u32) -> u32 {
        if bytes.is_empty() && self.header_drawn && !self.needs_full_repaint {
            return 0;
        }
        let Some((vis_cols, vis_rows)) = Self::geometry(fb) else {
            return 0;
        };
        if self.row >= vis_rows {
            self.row = vis_rows - 1;
        }
        let mut dirty_min_col = [u16::MAX; EARLY_CON_MAX_ROWS];
        let mut scrolled = false;
        self.feed_bytes(
            bytes,
            fg,
            vis_cols,
            vis_rows,
            &mut dirty_min_col,
            &mut scrolled,
        );
        self.flush_to_fb(fb, vis_cols, vis_rows, &dirty_min_col, scrolled)
    }

    fn geometry(fb: &HostFb) -> Option<(usize, usize)> {
        if fb.width < FONT_W * 16 || fb.height < BAR_H + Self::LINE_H * 3 {
            return None;
        }
        let vis_cols = ((fb.width.saturating_sub(Self::MARGIN_X * 2) / FONT_W) as usize)
            .clamp(1, EARLY_CON_MAX_COLS);
        let vis_rows =
            ((fb.height.saturating_sub(Self::BODY_TOP + Self::BOTTOM_PAD) / Self::LINE_H) as usize)
                .clamp(1, EARLY_CON_MAX_ROWS);
        Some((vis_cols, vis_rows))
    }

    fn advance_line(&mut self, vis_rows: usize, fg: u32, scrolled: &mut bool) {
        self.col = 0;
        if self.row + 1 < vis_rows {
            self.row += 1;
        } else {
            for r in 0..vis_rows.saturating_sub(1) {
                self.cells[r] = self.cells[r + 1];
                self.row_len[r] = self.row_len[r + 1];
                self.row_fg[r] = self.row_fg[r + 1];
            }
            let last = vis_rows - 1;
            self.cells[last] = [0u8; EARLY_CON_MAX_COLS];
            self.row_len[last] = 0;
            self.row_fg[last] = fg;
            self.row = last;
            self.scroll_count = self.scroll_count.saturating_add(1);
            *scrolled = true;
        }
    }

    fn put_cell(
        &mut self,
        ch: u8,
        fg: u32,
        vis_cols: usize,
        vis_rows: usize,
        dirty_min_col: &mut [u16; EARLY_CON_MAX_ROWS],
        scrolled: &mut bool,
    ) {
        if self.col >= vis_cols {
            self.advance_line(vis_rows, fg, scrolled);
        }
        let r = self.row;
        let c = self.col;
        if self.row_len[r] == 0 || c == 0 {
            self.row_fg[r] = fg;
        }
        self.cells[r][c] = ch;
        if (c as u16) < dirty_min_col[r] {
            dirty_min_col[r] = c as u16;
        }
        let new_len = (c + 1) as u16;
        if new_len > self.row_len[r] {
            self.row_len[r] = new_len;
        }
        self.col = c + 1;
    }

    fn feed_bytes(
        &mut self,
        bytes: &[u8],
        fg: u32,
        vis_cols: usize,
        vis_rows: usize,
        dirty_min_col: &mut [u16; EARLY_CON_MAX_ROWS],
        scrolled: &mut bool,
    ) {
        for &b in bytes {
            match b {
                b'\r' => {
                    self.col = 0;
                }
                b'\n' => {
                    self.advance_line(vis_rows, fg, scrolled);
                }
                0x08 => {
                    self.col = self.col.saturating_sub(1);
                }
                b'\t' => {
                    let spaces = 4 - (self.col % 4);
                    for _ in 0..spaces {
                        self.put_cell(b' ', fg, vis_cols, vis_rows, dirty_min_col, scrolled);
                    }
                }
                0x00 | 0x07 => {}
                _ => {
                    let ch = if (0x20..=0x7E).contains(&b) { b } else { b'?' };
                    self.put_cell(ch, fg, vis_cols, vis_rows, dirty_min_col, scrolled);
                }
            }
        }
    }

    fn flush_to_fb(
        &mut self,
        fb: &mut HostFb,
        vis_cols: usize,
        vis_rows: usize,
        dirty_min_col: &[u16; EARLY_CON_MAX_ROWS],
        mut scrolled: bool,
    ) -> u32 {
        let fb_w = fb.width;
        let fb_h = fb.height;
        let mut p = GopPainter { fb, written: 0 };

        if !self.header_drawn || self.needs_full_repaint {
            p.fill_rect(0, BAR_H, fb_w, fb_h.saturating_sub(BAR_H), Self::BG);
            p.fill_rect(0, BAR_H, fb_w, Self::HDR_H, Self::HDR_BG);
            p.draw_wrapped(
                Self::MARGIN_X,
                BAR_H + 4,
                Self::LINE_H,
                BAR_H + Self::HDR_H,
                b"hvOS console (GOP)",
                Self::HDR_FG,
                Self::HDR_BG,
            );
            self.header_drawn = true;
            self.needs_full_repaint = false;
            self.drawn_cursor = None;
            self.drawn_len = [0u16; EARLY_CON_MAX_ROWS];
            scrolled = true;
        }

        if let Some((cr, cc)) = self.drawn_cursor.take() {
            if cr < vis_rows && cc < vis_cols {
                let cx = Self::MARGIN_X + cc as u32 * FONT_W;
                let cy = Self::BODY_TOP + cr as u32 * Self::LINE_H + FONT_H;
                p.fill_rect(cx, cy, FONT_W, 2, Self::BG);
            }
        }

        for r in 0..vis_rows {
            let start_col = if scrolled {
                0usize
            } else if dirty_min_col[r] == u16::MAX {
                continue;
            } else {
                dirty_min_col[r] as usize
            };
            let cur_len = (self.row_len[r] as usize).min(vis_cols);
            let prev_len = (self.drawn_len[r] as usize).min(vis_cols);
            let end_col = cur_len.max(prev_len);
            if start_col >= end_col {
                self.drawn_len[r] = cur_len as u16;
                continue;
            }
            let y = Self::BODY_TOP + r as u32 * Self::LINE_H;
            let row_fg = if self.row_fg[r] != 0 {
                self.row_fg[r]
            } else {
                0x00E2_E8F0
            };
            for c in start_col..cur_len {
                let raw = self.cells[r][c];
                let ch = if raw == 0 { b' ' } else { raw };
                p.draw_char(Self::MARGIN_X + c as u32 * FONT_W, y, ch, row_fg, Self::BG);
            }
            if cur_len < prev_len {
                let clear_start = cur_len.max(start_col);
                let clear_x = Self::MARGIN_X + clear_start as u32 * FONT_W;
                let clear_cols = prev_len - clear_start;
                p.fill_rect(clear_x, y, clear_cols as u32 * FONT_W, FONT_H, Self::BG);
            }
            self.drawn_len[r] = cur_len as u16;
        }

        let cur_c = self.col.min(vis_cols - 1);
        let cur_r = self.row.min(vis_rows - 1);
        let cx = Self::MARGIN_X + cur_c as u32 * FONT_W;
        let cy = Self::BODY_TOP + cur_r as u32 * Self::LINE_H + FONT_H;
        p.fill_rect(cx, cy, FONT_W, 2, Self::CURSOR_FG);
        self.drawn_cursor = Some((cur_r, cur_c));

        p.written
    }
}

impl Default for EarlyFbConsole {
    fn default() -> Self {
        Self::new()
    }
}

/// FNV-1a over the pixel bytes of rows `y0..height` (visible `width` pixels per row); lets a
/// caller prove a region was not touched. Folded to 32 bits.
pub fn checksum_rows(fb: &HostFb, y0: u32) -> u32 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    if fb.scale_factor() == 1 && fb.dst_x == 0 && fb.dst_y == 0 {
        for y in y0..fb.height {
            let off = y as usize * fb.pitch as usize;
            let Some(row) = fb.pixels.get(off..off + fb.width as usize * 4) else {
                break;
            };
            for &b in row {
                h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    } else {
        for y in y0..fb.height {
            for x in 0..fb.width {
                let off = fb.vram_off(x as usize, y as usize);
                let Some(px) = fb.pixels.get(off..off + 4) else {
                    break;
                };
                for &b in px {
                    h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
    }
    (h ^ (h >> 32)) as u32
}

/// Cursor sprite width in pixels.
pub const CURSOR_W: u32 = 12;
/// Cursor sprite height in pixels.
pub const CURSOR_H: u32 = 19;
const CURSOR_PX: usize = (CURSOR_W * CURSOR_H) as usize;
const CURSOR_WHITE: u32 = 0x00FF_FFFF;
const CURSOR_BLACK: u32 = 0x0000_0000;
/// Arrow sprite: `W` white outline, `B` black fill, `.` transparent (hotspot = top-left).
const CURSOR_SPRITE: [&[u8; CURSOR_W as usize]; CURSOR_H as usize] = [
    b"W...........",
    b"WW..........",
    b"WBW.........",
    b"WBBW........",
    b"WBBBW.......",
    b"WBBBBW......",
    b"WBBBBBW.....",
    b"WBBBBBBW....",
    b"WBBBBBBBW...",
    b"WBBBBBBBBW..",
    b"WBBBBBWWWWW.",
    b"WBBWBBW.....",
    b"WBW.WBBW....",
    b"WW..WBBW....",
    b"W....WBBW...",
    b".....WBBW...",
    b"......WBBW..",
    b"......WBBW..",
    b".......WW...",
];

/// Software cursor over the host framebuffer. The pixels under the sprite are saved before it
/// is drawn and put back before every move, hide or foreign write (`lift`), so no trail is
/// left behind. Fixed-size state only: no heap, usable from the hypervisor's static.
pub struct CursorOverlay {
    x: i32,
    y: i32,
    /// The caller wants the cursor visible.
    shown: bool,
    /// The sprite is currently painted into the framebuffer (`saved` is valid).
    drawn: bool,
    saved: [u32; CURSOR_PX],
}

impl Default for CursorOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl CursorOverlay {
    pub const fn new() -> Self {
        Self {
            x: 0,
            y: 0,
            shown: false,
            drawn: false,
            saved: [0; CURSOR_PX],
        }
    }

    /// The cursor is meant to be visible.
    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// Put the saved pixels back (no-op when the sprite is not painted). The cursor stays
    /// "shown", so `compose` can paint it again after other drawing.
    pub fn lift(&mut self, fb: &mut HostFb) {
        if !self.drawn {
            return;
        }
        self.drawn = false;
        let mut row = [0u8; CURSOR_W as usize * 4];
        for sy in 0..CURSOR_H as i32 {
            let py = self.y + sy;
            if py < 0 || py >= fb.height as i32 {
                continue;
            }
            let sx0 = (-self.x).max(0);
            let sx1 = (fb.width as i32 - self.x).min(CURSOR_W as i32);
            if sx0 >= sx1 {
                continue;
            }
            let n = (sx1 - sx0) as usize;
            for j in 0..n {
                let sx = (sx0 + j as i32) as usize;
                let idx = sy as usize * CURSOR_W as usize + sx;
                row[j * 4..j * 4 + 4].copy_from_slice(&self.saved[idx].to_le_bytes());
            }
            let _ = fb.write_row_vram_only((self.x + sx0) as usize, py as usize, &row[..n * 4]);
        }
    }

    /// Save the pixels under the sprite and paint it, if the cursor is shown.
    pub fn compose(&mut self, fb: &mut HostFb) {
        if !self.shown || self.drawn {
            return;
        }
        let mut row = [0u8; CURSOR_W as usize * 4];
        for sy in 0..CURSOR_H as i32 {
            let py = self.y + sy;
            if py < 0 || py >= fb.height as i32 {
                continue;
            }
            let sx0 = (-self.x).max(0);
            let sx1 = (fb.width as i32 - self.x).min(CURSOR_W as i32);
            if sx0 >= sx1 {
                continue;
            }
            let n = (sx1 - sx0) as usize;
            let mut valid = true;
            for j in 0..n {
                let sx = (sx0 + j as i32) as usize;
                let px = (self.x + sx as i32) as usize;
                let Some(bg) = fb.read_px_for_cursor(px, py as usize) else {
                    valid = false;
                    break;
                };
                let idx = sy as usize * CURSOR_W as usize + sx;
                self.saved[idx] = bg;
                let v = match CURSOR_SPRITE[sy as usize][sx] {
                    b'W' => CURSOR_WHITE,
                    b'B' => CURSOR_BLACK,
                    _ => bg,
                };
                row[j * 4..j * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            if valid {
                let _ = fb.write_row_vram_only((self.x + sx0) as usize, py as usize, &row[..n * 4]);
            }
        }
        self.drawn = true;
    }

    /// Restore the old backing, then show the cursor with its hotspot at `(x, y)`.
    pub fn move_to(&mut self, fb: &mut HostFb, x: i32, y: i32) {
        self.lift(fb);
        self.x = x;
        self.y = y;
        self.shown = true;
        self.compose(fb);
    }

    /// Restore the backing and hide the cursor.
    pub fn hide(&mut self, fb: &mut HostFb) {
        self.lift(fb);
        self.shown = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Guest RAM with a hole: `[0, ram.len())` is valid.
    struct Ram(Vec<u8>);

    impl GuestMem for Ram {
        fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()> {
            let s = self.0.get(gpa as usize..gpa as usize + out.len())?;
            out.copy_from_slice(s);
            Some(())
        }
    }

    fn hdr(ty: u32) -> Vec<u8> {
        let mut h = vec![0u8; HDR_LEN];
        h[..4].copy_from_slice(&ty.to_le_bytes());
        h
    }

    fn cmd(ty: u32, words: &[u32]) -> Vec<u8> {
        let mut v = hdr(ty);
        for w in words {
            v.extend_from_slice(&w.to_le_bytes());
        }
        v
    }

    fn run(g: &mut Gpu2d, req: &[u8], ram: &Ram, fb: Option<&mut HostFb>) -> u32 {
        let mut out = [0u8; DISPLAY_INFO_LEN];
        let n = g.handle_ctrl(req, ram, fb, &mut out);
        assert_eq!(n, HDR_LEN);
        u32_at(&out, 0)
    }

    fn attach(id: u32, entries: &[(u64, u32)]) -> Vec<u8> {
        let mut v = cmd(CMD_RESOURCE_ATTACH_BACKING, &[id, entries.len() as u32]);
        for &(a, l) in entries {
            v.extend_from_slice(&a.to_le_bytes());
            v.extend_from_slice(&l.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
        }
        v
    }

    #[test]
    fn full_lifecycle_and_scatter_gather_blit() {
        // 4x2 resource whose 32 bytes are split over two non-adjacent, out-of-order extents.
        let mut ram = Ram(vec![0u8; 256]);
        for i in 0..16 {
            ram.0[100 + i] = 0x10 + i as u8; // second half (row 1) lives at 100
            ram.0[32 + i] = 0x80 + i as u8; // first half (row 0) lives at 32
        }
        let mut g = Gpu2d::new();
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_RESOURCE_CREATE_2D, &[1, 2, 4, 2]),
                &ram,
                None
            ),
            RESP_OK_NODATA
        );
        assert_eq!(
            run(&mut g, &attach(1, &[(32, 16), (100, 16)]), &ram, None),
            RESP_OK_NODATA
        );
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_SET_SCANOUT, &[0, 0, 4, 2, 0, 1]),
                &ram,
                None
            ),
            RESP_OK_NODATA
        );
        let mut t = cmd(CMD_TRANSFER_TO_HOST_2D, &[0, 0, 4, 2]);
        t.extend_from_slice(&0u64.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(run(&mut g, &t, &ram, None), RESP_OK_NODATA);
        assert_eq!(g.stats.transfers, 1);

        // Host fb 3x3 (pitch 16): the 4x2 resource is clamped to 3 columns.
        let mut px = vec![0u8; 16 * 3];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut px,
            width: 3,
            height: 3,
            pitch: 16,
        };
        let f = cmd(CMD_RESOURCE_FLUSH, &[0, 0, 4, 2, 1, 0]);
        assert_eq!(run(&mut g, &f, &ram, Some(&mut fb)), RESP_OK_NODATA);
        assert_eq!(g.stats.flushes, 1);
        assert_eq!(g.stats.blit_px, 6);
        assert_eq!(g.stats.nonzero_px, 6);
        assert_ne!(g.stats.checksum, FNV_BASIS);
        assert_eq!(&px[0..12], &ram.0[32..44]);
        assert_eq!(&px[16..28], &ram.0[100..112]);
        assert_eq!(&px[12..16], &[0; 4]); // column 3 not written
        assert!(px[32..].iter().all(|&b| b == 0)); // row 2 untouched

        assert_eq!(
            run(&mut g, &cmd(CMD_RESOURCE_UNREF, &[1, 0]), &ram, None),
            RESP_OK_NODATA
        );
        assert_eq!(g.resource_count(), 0);
        assert_eq!(g.scanout_resource(), 0);
    }

    #[test]
    fn explicit_rect_blit_clips_and_takes_pending_damage() {
        // 8x4 resource: pixel (x, y) holds the value y*8 + x + 1.
        let mut ram = Ram(vec![0u8; 4096]);
        for y in 0..4u32 {
            for x in 0..8u32 {
                let i = (y * 32 + x * 4) as usize;
                ram.0[i..i + 4].copy_from_slice(&(y * 8 + x + 1).to_le_bytes());
            }
        }
        let mut g = Gpu2d::new();
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_RESOURCE_CREATE_2D, &[8, 2, 8, 4]),
                &ram,
                None
            ),
            RESP_OK_NODATA
        );
        assert_eq!(
            run(&mut g, &attach(8, &[(0, 128)]), &ram, None),
            RESP_OK_NODATA
        );
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_SET_SCANOUT, &[0, 0, 8, 4, 0, 8]),
                &ram,
                None
            ),
            RESP_OK_NODATA
        );
        let mut px = vec![0u8; 8 * 4 * 4];
        {
            let mut fb = HostFb {
                shadow: None,
                write_only_vram: false,
                scale: 1,
                dst_x: 0,
                dst_y: 0,
                pixels: &mut px,
                width: 8,
                height: 4,
                pitch: 32,
            };
            // Copy the 4x2 sub-rect at (2, 1) to host (1, 2).
            let n = g.blit_rect(&ram, &mut fb, 2, 1, 1, 2, 4, 2).unwrap();
            assert_eq!(n, 8);
            // Oversized request: source clips at the scanout edge; the host fb clamps the rest.
            let n = g.blit_rect(&ram, &mut fb, 6, 3, 6, 2, 8, 8).unwrap();
            assert_eq!(n, 2); // 2 columns x 1 row visible in both directions
            assert_eq!(
                g.blit_rect(&ram, &mut fb, 0, 0, 0, 0, 0, 4),
                Err(BlitRectError::Invalid)
            );
            assert_eq!(
                g.blit_rect(&ram, &mut fb, 8, 0, 0, 0, 4, 4),
                Err(BlitRectError::Invalid)
            );
        }
        for row in 0..2usize {
            for col in 0..4usize {
                let want = (11 + row * 8 + col) as u32;
                let off = (2 + row) * 32 + (1 + col) * 4;
                assert_eq!(&px[off..off + 4], &want.to_le_bytes());
            }
        }
        // Surrounding pixels untouched: row 0, the left column and the right column stay zero.
        assert!(px[0..32].iter().all(|&b| b == 0));
        assert!(px[32..36].iter().all(|&b| b == 0));
        assert!(px[84..88].iter().all(|&b| b == 0));
        // Explicit blits never invent damage.
        assert!(g.take_dirty().0.is_empty());

        // A guest flush of 3x2 at (1, 1) becomes the pending damage box until it is taken.
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut px,
            width: 8,
            height: 4,
            pitch: 32,
        };
        let f = cmd(CMD_RESOURCE_FLUSH, &[1, 1, 3, 2, 8, 0]);
        assert_eq!(run(&mut g, &f, &ram, Some(&mut fb)), RESP_OK_NODATA);
        drop(fb);
        let (d, seq) = g.take_dirty();
        assert_eq!((d.x, d.y, d.w, d.h), (1, 1, 3, 2));
        assert!(seq >= 1);
        assert!(g.take_dirty().0.is_empty());
    }

    #[test]
    fn scanout_offset_and_host_clamp() {
        // 8x1 resource, scanout shows columns 4..8; flush of the whole row lands at host x 0..4,
        // host fb is only 2 wide.
        let mut ram = Ram(vec![0u8; 64]);
        for i in 0..32 {
            ram.0[i] = i as u8 + 1;
        }
        let mut g = Gpu2d::new();
        run(
            &mut g,
            &cmd(CMD_RESOURCE_CREATE_2D, &[7, 1, 8, 1]),
            &ram,
            None,
        );
        run(&mut g, &attach(7, &[(0, 32)]), &ram, None);
        run(
            &mut g,
            &cmd(CMD_SET_SCANOUT, &[4, 0, 4, 1, 0, 7]),
            &ram,
            None,
        );
        let mut px = vec![0u8; 8];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut px,
            width: 2,
            height: 1,
            pitch: 8,
        };
        let f = cmd(CMD_RESOURCE_FLUSH, &[0, 0, 8, 1, 7, 0]);
        run(&mut g, &f, &ram, Some(&mut fb));
        assert_eq!(g.stats.blit_px, 2);
        assert_eq!(&px[..], &ram.0[16..24]);
    }

    #[test]
    fn errors() {
        let ram = Ram(vec![0u8; 64]);
        let mut g = Gpu2d::new();
        let bad_fmt = cmd(CMD_RESOURCE_CREATE_2D, &[1, 67, 4, 4]);
        assert_eq!(
            run(&mut g, &bad_fmt, &ram, None),
            RESP_ERR_INVALID_PARAMETER
        );
        let id0 = cmd(CMD_RESOURCE_CREATE_2D, &[0, 1, 4, 4]);
        assert_eq!(run(&mut g, &id0, &ram, None), RESP_ERR_INVALID_RESOURCE_ID);
        run(
            &mut g,
            &cmd(CMD_RESOURCE_CREATE_2D, &[1, 1, 4, 4]),
            &ram,
            None,
        );
        let dup = cmd(CMD_RESOURCE_CREATE_2D, &[1, 1, 4, 4]);
        assert_eq!(run(&mut g, &dup, &ram, None), RESP_ERR_INVALID_RESOURCE_ID);
        // Backing too small for 4x4x4 = 64 bytes.
        assert_eq!(
            run(&mut g, &attach(1, &[(0, 32)]), &ram, None),
            RESP_ERR_INVALID_PARAMETER
        );
        // Entry count larger than the request.
        let mut short = cmd(CMD_RESOURCE_ATTACH_BACKING, &[1, 5]);
        short.extend_from_slice(&[0; 16]);
        assert_eq!(run(&mut g, &short, &ram, None), RESP_ERR_INVALID_PARAMETER);
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_SET_SCANOUT, &[0, 0, 4, 4, 1, 1]),
                &ram,
                None
            ),
            RESP_ERR_INVALID_SCANOUT_ID
        );
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_SET_SCANOUT, &[0, 0, 5, 4, 0, 1]),
                &ram,
                None
            ),
            RESP_ERR_INVALID_PARAMETER
        );
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, 4, 4, 9, 0]),
                &ram,
                None
            ),
            RESP_ERR_INVALID_RESOURCE_ID
        );
        assert_eq!(
            run(&mut g, &cmd(CMD_RESOURCE_UNREF, &[9, 0]), &ram, None),
            RESP_ERR_INVALID_RESOURCE_ID
        );
        // Flushing a resource that is not the scanout is a no-op.
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, 4, 4, 1, 0]),
                &ram,
                None
            ),
            RESP_OK_NODATA
        );
        assert_eq!(g.stats.flushes, 0);
    }

    #[test]
    fn detach_unref_and_reset_free_everything() {
        let ram = Ram(vec![0u8; 64]);
        let mut g = Gpu2d::new();
        for id in 1..=3 {
            run(
                &mut g,
                &cmd(CMD_RESOURCE_CREATE_2D, &[id, 2, 4, 4]),
                &ram,
                None,
            );
            run(&mut g, &attach(id, &[(0, 64)]), &ram, None);
        }
        run(
            &mut g,
            &cmd(CMD_SET_SCANOUT, &[0, 0, 4, 4, 0, 2]),
            &ram,
            None,
        );
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_RESOURCE_DETACH_BACKING, &[1, 0]),
                &ram,
                None
            ),
            RESP_OK_NODATA
        );
        run(&mut g, &cmd(CMD_RESOURCE_UNREF, &[2, 0]), &ram, None);
        assert_eq!(g.scanout_resource(), 0);
        assert_eq!(g.resource_count(), 2);
        g.reset();
        assert_eq!(g.resource_count(), 0);
    }

    #[test]
    fn non_2d_commands_fall_through() {
        let ram = Ram(vec![]);
        let mut g = Gpu2d::new();
        let mut out = [0u8; DISPLAY_INFO_LEN];
        let n = g.handle_ctrl(&hdr(gpu::CMD_GET_DISPLAY_INFO), &ram, None, &mut out);
        assert_eq!(n, DISPLAY_INFO_LEN);
        assert_eq!(run(&mut g, &hdr(0x0200), &ram, None), RESP_ERR_UNSPEC);
    }

    #[test]
    fn tiled_viewport_scales_clips_and_draws_border() {
        // 4x2 resource shown 1:1 as the scanout, scaled 2x into a 8x4 viewport at (2, 2)
        // on a 16x10 host fb with a 4px border (clipped at the top-left).
        let mut ram = Ram(vec![0u8; 32]);
        for i in 0..8 {
            ram.0[i * 4] = i as u8 + 1; // distinct non-zero blue per pixel
        }
        let mut g = Gpu2d::new();
        run(
            &mut g,
            &cmd(CMD_RESOURCE_CREATE_2D, &[1, 2, 4, 2]),
            &ram,
            None,
        );
        run(&mut g, &attach(1, &[(0, 32)]), &ram, None);
        run(
            &mut g,
            &cmd(CMD_SET_SCANOUT, &[0, 0, 4, 2, 0, 1]),
            &ram,
            None,
        );
        g.viewport = ScanoutViewport {
            x: 2,
            y: 2,
            w: 8,
            h: 4,
            border_argb: 0x0022_AAFF,
            visible: true,
        };
        let mut px = vec![0u8; 16 * 10 * 4];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut px,
            width: 16,
            height: 10,
            pitch: 64,
        };
        let f = cmd(CMD_RESOURCE_FLUSH, &[0, 0, 4, 2, 1, 0]);
        run(&mut g, &f, &ram, Some(&mut fb));
        assert_eq!(g.stats.tiled_px, 32);
        let at =
            |x: usize, y: usize| u32::from_le_bytes(px[y * 64 + x * 4..][..4].try_into().unwrap());
        assert_eq!(at(2, 2), 1); // top-left source pixel, scaled 2x
        assert_eq!(at(3, 3), 1);
        assert_eq!(at(4, 2), 2);
        assert_eq!(at(9, 5), 8);
        assert_eq!(at(1, 2), 0x0022_AAFF); // border, left of the viewport
        assert_eq!(at(10, 6), 0x0022_AAFF); // border, below-right corner
        assert_eq!(at(14, 9), 0); // outside border untouched
        // Hidden viewport: no pixels written.
        g.viewport.visible = false;
        let before = g.stats.tiled_px;
        run(&mut g, &f, &ram, None);
        assert_eq!(g.stats.tiled_px, before);
    }

    fn bar_fb(buf: &mut Vec<u8>) -> HostFb<'_> {
        HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: buf.as_mut_slice(),
            width: 1280,
            height: 80,
            pitch: 1280 * 4,
        }
    }

    #[test]
    fn glyphs_have_ink_and_fallback() {
        assert!(glyph(b'H').iter().any(|&b| b != 0));
        assert_eq!(glyph(b' '), &[0u8; 16]);
        assert_eq!(glyph(0x01), glyph(b'?'));
        assert_eq!(glyph(0xFF), glyph(b'?'));
    }

    #[test]
    fn bar_only_touches_top_rows() {
        let mut buf = vec![0xA5u8; 1280 * 4 * 80];
        let before = buf.clone();
        let st = BarState {
            left: Some(2),
            right: Some(3),
            focused: 2,
        };
        let n = render_status_bar(&mut bar_fb(&mut buf), &st);
        assert!(n > 1000);
        let split = BAR_H as usize * 1280 * 4;
        assert_eq!(buf[split..], before[split..]);
        assert_ne!(buf[..split], before[..split]);
    }

    #[test]
    fn bar_focus_changes_pixels_and_checksum_ignores_bar() {
        let mut a = vec![0u8; 1280 * 4 * 80];
        let mut b = a.clone();
        let mk = |focused| BarState {
            left: Some(2),
            right: Some(3),
            focused,
        };
        render_status_bar(&mut bar_fb(&mut a), &mk(2));
        render_status_bar(&mut bar_fb(&mut b), &mk(3));
        assert_ne!(a, b);
        assert_eq!(
            checksum_rows(&bar_fb(&mut a), BAR_GUARD_Y),
            checksum_rows(&bar_fb(&mut b), BAR_GUARD_Y)
        );
        assert_ne!(
            checksum_rows(&bar_fb(&mut a), 0),
            checksum_rows(&bar_fb(&mut b), 0)
        );
    }

    #[test]
    fn bar_clips_to_small_framebuffer() {
        let mut buf = vec![0u8; 100 * 4 * 20];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut buf,
            width: 100,
            height: 20,
            pitch: 400,
        };
        let st = BarState {
            left: Some(12),
            right: None,
            focused: u32::MAX,
        };
        assert!(render_status_bar(&mut fb, &st) > 0);
    }

    fn cursor_fb(buf: &mut [u8]) -> HostFb<'_> {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i as u32).wrapping_mul(2_654_435_761) as u8 | 1;
        }
        HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: buf,
            width: FULL_W,
            height: FULL_H,
            pitch: FULL_W * 4,
        }
    }

    #[test]
    fn cursor_sprite_is_12x19() {
        assert_eq!(CURSOR_SPRITE.len(), 19);
        assert!(CURSOR_SPRITE.iter().all(|r| r.len() == 12));
        assert!(
            CURSOR_SPRITE
                .iter()
                .flat_map(|r| r.iter())
                .all(|c| b"WB.".contains(c))
        );
    }

    #[test]
    fn cursor_draws_and_hide_restores() {
        let mut buf = vec![0u8; (FULL_W * FULL_H * 4) as usize];
        let mut fb = cursor_fb(&mut buf);
        let base = checksum_rows(&fb, 0);
        let mut c = CursorOverlay::new();
        c.move_to(&mut fb, 100, 50);
        assert_ne!(checksum_rows(&fb, 0), base);
        let off = 50 * fb.pitch as usize + 100 * 4;
        assert_eq!(&fb.pixels[off..off + 4], &CURSOR_WHITE.to_le_bytes());
        let off = 52 * fb.pitch as usize + 101 * 4;
        assert_eq!(&fb.pixels[off..off + 4], &CURSOR_BLACK.to_le_bytes());
        c.hide(&mut fb);
        assert_eq!(checksum_rows(&fb, 0), base);
        assert!(!c.is_shown());
    }

    #[test]
    fn cursor_moves_leave_no_trail() {
        let mut buf = vec![0u8; (FULL_W * FULL_H * 4) as usize];
        let mut fb = cursor_fb(&mut buf);
        let base = checksum_rows(&fb, 0);
        let mut c = CursorOverlay::new();
        for &(x, y) in &[(10, 10), (11, 12), (600, 30), (601, 44), (900, 700)] {
            c.move_to(&mut fb, x, y);
        }
        c.hide(&mut fb);
        assert_eq!(checksum_rows(&fb, 0), base);
        // Rows below the cursor's last position are never touched while it is there.
        c.move_to(&mut fb, 5, 5);
        let below = checksum_rows(&fb, 5 + CURSOR_H);
        c.hide(&mut fb);
        c.move_to(&mut fb, 5, 5);
        assert_eq!(checksum_rows(&fb, 5 + CURSOR_H), below);
    }

    #[test]
    fn cursor_clips_at_every_edge() {
        let mut buf = vec![0u8; (FULL_W * FULL_H * 4) as usize];
        let mut fb = cursor_fb(&mut buf);
        let base = checksum_rows(&fb, 0);
        let mut c = CursorOverlay::new();
        for &(x, y) in &[
            (1275, 10),
            (10, 795),
            (1279, 799),
            (1280, 800),
            (-5, -5),
            (-12, 3),
            (3, -19),
            (100_000, 100_000),
        ] {
            c.move_to(&mut fb, x, y);
            c.move_to(&mut fb, 0, 0);
            c.hide(&mut fb);
            assert_eq!(checksum_rows(&fb, 0), base, "({x},{y})");
        }
        c.move_to(&mut fb, 1275, 795);
        let off = 795 * fb.pitch as usize + 1275 * 4;
        assert_eq!(&fb.pixels[off..off + 4], &CURSOR_WHITE.to_le_bytes());
    }

    #[test]
    fn cursor_survives_foreign_draws_when_lifted() {
        let mut buf = vec![0u8; (FULL_W * FULL_H * 4) as usize];
        let mut fb = cursor_fb(&mut buf);
        let mut c = CursorOverlay::new();
        c.move_to(&mut fb, 20, 10);
        // A bar redraw over the cursor, bracketed by lift/compose.
        c.lift(&mut fb);
        let st = BarState {
            left: Some(2),
            right: Some(3),
            focused: 2,
        };
        render_status_bar(&mut fb, &st);
        let bar = checksum_rows(&fb, 0);
        c.compose(&mut fb);
        assert_ne!(checksum_rows(&fb, 0), bar);
        c.hide(&mut fb);
        // Backing was re-saved from the new bar, so hiding yields exactly the bar.
        assert_eq!(checksum_rows(&fb, 0), bar);
    }

    #[test]
    fn status_bar_tabs_renders_pills_mode_and_clip_within_bar_h() {
        let pills = [
            TabPill {
                dom_id: 2,
                label: b"WORK",
                accent_rgb: 0x0038_BDF8,
                is_disposable: false,
            },
            TabPill {
                dom_id: 3,
                label: b"VAULT",
                accent_rgb: 0x00F4_3F5E,
                is_disposable: false,
            },
            TabPill {
                dom_id: 4,
                label: b"DEV",
                accent_rgb: 0x0010_B981,
                is_disposable: false,
            },
        ];
        let mut buf_a = vec![0x5Au8; (FULL_W * 64 * 4) as usize];
        let mut fb_a = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut buf_a,
            width: FULL_W,
            height: 64,
            pitch: FULL_W * 4,
        };
        let below_before = checksum_rows(&fb_a, BAR_H);
        let st_split = TabBarState {
            tabs: &pills,
            active_idx: Some(0),
            split_mode: true,
            hud: None,
            comp: None,
        };
        let written = render_status_bar_tabs(&mut fb_a, &st_split, None);
        assert!(written > 0);
        assert_eq!(checksum_rows(&fb_a, BAR_H), below_before);
        let sum_split_tab0 = checksum_rows(&fb_a, 0);

        let st_split_tab1 = TabBarState {
            tabs: &pills,
            active_idx: Some(1),
            split_mode: true,
            hud: None,
            comp: None,
        };
        render_status_bar_tabs(&mut fb_a, &st_split_tab1, None);
        let sum_split_tab1 = checksum_rows(&fb_a, 0);
        assert_ne!(sum_split_tab0, sum_split_tab1);

        let st_tabbed = TabBarState {
            tabs: &pills,
            active_idx: Some(1),
            split_mode: false,
            hud: None,
            comp: None,
        };
        render_status_bar_tabs(&mut fb_a, &st_tabbed, None);
        let sum_tabbed_tab1 = checksum_rows(&fb_a, 0);
        assert_ne!(sum_split_tab1, sum_tabbed_tab1);

        render_status_bar_tabs(&mut fb_a, &st_tabbed, Some((2, 20)));
        let sum_with_clip = checksum_rows(&fb_a, 0);
        assert_ne!(sum_tabbed_tab1, sum_with_clip);
        assert_eq!(checksum_rows(&fb_a, BAR_H), below_before);
    }

    #[test]
    fn cyber_druid_hud_renders_telemetry_without_colliding_with_four_tabs() {
        let pills = [
            TabPill {
                dom_id: 2,
                label: b"GUI",
                accent_rgb: 0x0006_B6D4,
                is_disposable: false,
            },
            TabPill {
                dom_id: 3,
                label: b"VAULT",
                accent_rgb: 0x00EF_4444,
                is_disposable: false,
            },
            TabPill {
                dom_id: 4,
                label: b"DEV",
                accent_rgb: 0x00A8_55F7,
                is_disposable: false,
            },
            TabPill {
                dom_id: 5,
                label: b"DISP",
                accent_rgb: 0x00F5_9E0B,
                is_disposable: true,
            },
        ];
        let mut buf = vec![0x5Au8; (FULL_W * 64 * 4) as usize];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut buf,
            width: FULL_W,
            height: 64,
            pitch: FULL_W * 4,
        };
        let below_before = checksum_rows(&fb, BAR_H);
        let st_on = TabBarState {
            tabs: &pills,
            active_idx: Some(0),
            split_mode: false,
            hud: Some(HudTelemetry {
                active_vcpus: 2,
                free_ram_mib: 1448,
                audio_on: true,
            }),
            comp: None,
        };
        let written_on = render_status_bar_tabs(&mut fb, &st_on, Some((2, 30)));
        assert!(written_on > 35_000);
        assert_eq!(checksum_rows(&fb, BAR_H), below_before);
        let sum_on = checksum_rows(&fb, 0);

        let st_mute = TabBarState {
            tabs: &pills,
            active_idx: Some(1),
            split_mode: false,
            hud: Some(HudTelemetry {
                active_vcpus: 1,
                free_ram_mib: 1448,
                audio_on: false,
            }),
            comp: None,
        };
        let written_mute = render_status_bar_tabs(&mut fb, &st_mute, Some((2, 30)));
        assert!(written_mute > 35_000);
        assert_ne!(sum_on, checksum_rows(&fb, 0));
        assert_eq!(checksum_rows(&fb, BAR_H), below_before);
    }

    #[test]
    fn comp_badges_format_and_hitboxes() {
        let mut buf = [0u8; 64];
        let c_off = CompBadges::default();
        let n = format_comp_badges(c_off, &mut buf);
        assert_eq!(&buf[..n], b"NET:DN FW:OFF VPN:DN USB:OFF CRYPT:LOCK");

        let c_on = CompBadges {
            net_up: true,
            fw_up: true,
            vpn_up: true,
            usb_attached: true,
            crypt_open: true,
        };
        let n2 = format_comp_badges(c_on, &mut buf);
        assert_eq!(&buf[..n2], b"NET:UP FW:ON VPN:UP USB:ON CRYPT:OPEN");

        const FULL_W: u32 = 1280;
        let pills = [
            TabPill {
                dom_id: 2,
                label: b"WORK",
                accent_rgb: 0x06B6D4,
                is_disposable: false,
            },
            TabPill {
                dom_id: 3,
                label: b"DISP",
                accent_rgb: 0xF59E0B,
                is_disposable: true,
            },
        ];
        let st_a = TabBarState {
            tabs: &pills,
            active_idx: Some(0),
            split_mode: false,
            hud: Some(HudTelemetry {
                active_vcpus: 2,
                free_ram_mib: 1024,
                audio_on: true,
            }),
            comp: Some(c_off),
        };
        let st_b = TabBarState {
            comp: Some(c_on),
            ..st_a
        };
        let mut fb_buf = alloc::vec![0u8; (FULL_W * 64 * 4) as usize];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut fb_buf,
            width: FULL_W,
            height: 64,
            pitch: FULL_W * 4,
        };
        let px_a = render_status_bar_tabs(&mut fb, &st_a, None);
        let sum_a = checksum_rows(&fb, 0);
        let px_b = render_status_bar_tabs(&mut fb, &st_b, None);
        let sum_b = checksum_rows(&fb, 0);
        assert!(px_a > 35_000 && px_b > 35_000);
        assert_ne!(sum_a, sum_b);

        let tab_specs = [
            TopBarTab {
                dom_id: 2,
                label: b"WORK",
                is_disposable: false,
            },
            TopBarTab {
                dom_id: 3,
                label: b"DISP",
                is_disposable: true,
            },
        ];
        let hud_spec = Some(TopBarHudSpec {
            active_vcpus: 2,
            free_ram_mib: 1024,
            audio_on: true,
        });
        let (boxes, count) =
            compute_topbar_hitboxes(FULL_W, &tab_specs, false, hud_spec, Some(c_off));
        assert_eq!(count, 8); // Tab(0), Tab(1), AddTab, AddDeb, ModeToggle, SndToggle, VpnToggle, UsbToggle
        for hb in boxes[..count].iter().flatten() {
            let mid = hb.x + hb.w / 2;
            assert_eq!(
                hit_test_topbar(FULL_W, &tab_specs, false, hud_spec, Some(c_off), mid, 16),
                Some(hb.hit)
            );
            assert_eq!(
                hit_test_topbar(FULL_W, &tab_specs, false, hud_spec, Some(c_off), mid, BAR_H),
                None
            );
        }
    }

    #[test]
    fn dirty_rect_partial_flushes_reduce_blitted_pixels_by_over_50_pct() {
        let a = DirtyRect {
            x: 10,
            y: 20,
            w: 30,
            h: 40,
        };
        let b = DirtyRect {
            x: 25,
            y: 10,
            w: 50,
            h: 20,
        };
        assert_eq!(
            a.union(b),
            DirtyRect {
                x: 10,
                y: 10,
                w: 65,
                h: 50
            }
        );

        let mut g = Gpu2d::new();
        g.viewport = ScanoutViewport {
            x: 8,
            y: 40,
            w: 128,
            h: 64,
            border_argb: 0xFF06_B6D4,
            visible: true,
        };
        let mem = Ram(vec![0x55u8; 128 * 64 * 4]);
        let mut fb_buf = vec![0u8; 256 * 128 * 4];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut fb_buf,
            width: 256,
            height: 128,
            pitch: 256 * 4,
        };
        let mut out = [0u8; DISPLAY_INFO_LEN];
        let n = g.handle_ctrl(
            &cmd(CMD_RESOURCE_CREATE_2D, &[1, 1, 128, 64]),
            &mem,
            None,
            &mut out,
        );
        assert_eq!(u32_at(&out[..n], 0), RESP_OK_NODATA);
        let mut att = vec![];
        att.extend_from_slice(&1u32.to_le_bytes());
        att.extend_from_slice(&1u32.to_le_bytes());
        att.extend_from_slice(&0u64.to_le_bytes());
        att.extend_from_slice(&((128 * 64 * 4) as u32).to_le_bytes());
        att.extend_from_slice(&0u32.to_le_bytes());
        let mut att_req = Vec::with_capacity(HDR_LEN + att.len());
        att_req.extend_from_slice(&CMD_RESOURCE_ATTACH_BACKING.to_le_bytes());
        att_req.extend_from_slice(&[0u8; HDR_LEN - 4]);
        att_req.extend_from_slice(&att);
        g.handle_ctrl(&att_req, &mem, None, &mut out);
        g.handle_ctrl(
            &cmd(CMD_SET_SCANOUT, &[0, 0, 128, 64, 0, 1]),
            &mem,
            None,
            &mut out,
        );

        // Initial flush triggers full-viewport blit (force_full_blit = true).
        g.handle_ctrl(
            &cmd(CMD_RESOURCE_FLUSH, &[0, 0, 128, 64, 1, 0]),
            &mem,
            Some(&mut fb),
            &mut out,
        );
        assert_eq!(g.stats.actual_blitted_px, 128 * 64);

        // 8 small cursor/terminal dirty-rect flushes (16x16 each = 256 px vs 8192 px full).
        for i in 0..8u32 {
            g.handle_ctrl(
                &cmd(CMD_RESOURCE_FLUSH, &[i * 8, 8, 16, 16, 1, 0]),
                &mem,
                Some(&mut fb),
                &mut out,
            );
        }
        assert_eq!(g.stats.dirty_flushes, 8);
        assert!(
            g.stats.blit_reduction_pct() >= 80,
            "expected >= 80% blit reduction, got {}%",
            g.stats.blit_reduction_pct()
        );

        // Tab switch marks full dirty -> next explicit blit copies full viewport.
        g.mark_full_dirty();
        let full_px = g.blit_dirty_or_full(&mem, Some(&mut fb), false);
        assert_eq!(full_px, 128 * 64);
    }

    #[test]
    fn sanitize_host_fb_validates_gop_geometry() {
        // Normal 1280x800 framebuffer.
        assert_eq!(
            sanitize_host_fb(1280 * 800 * 4, 1280, 800, 1280 * 4),
            Some((1280, 800, 5120))
        );
        // Pitch not a multiple of 4 -> rejected.
        assert_eq!(
            sanitize_host_fb(1280 * 800 * 4, 1280, 800, 1280 * 4 + 2),
            None
        );
        // Pitch smaller than width*4 -> rejected.
        assert_eq!(sanitize_host_fb(1280 * 800 * 4, 1280, 800, 1000), None);
        // Zero width/height -> rejected.
        assert_eq!(sanitize_host_fb(0, 0, 800, 5120), None);
        assert_eq!(sanitize_host_fb(4096, 1280, 0, 5120), None);
        // Height taller than the mapped buffer -> clamped to usable rows.
        assert_eq!(
            sanitize_host_fb(5120 * 10, 1280, 800, 5120),
            Some((1280, 10, 5120))
        );
        // Buffer too small for even one row -> rejected.
        assert_eq!(sanitize_host_fb(5120 - 1, 1280, 800, 5120), None);
        // Overflow guard.
        assert_eq!(sanitize_host_fb(usize::MAX, 1280, 800, u64::MAX - 3), None);
    }

    #[test]
    fn tab_launcher_modal_renders_and_hit_tests_rows() {
        let mut buf = vec![0u8; (1280 * 800 * 4) as usize];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut buf,
            width: 1280,
            height: 800,
            pitch: 1280 * 4,
        };
        let px = render_tab_launcher(&mut fb, Some(3));
        assert!(px > 50_000);
        let (mx, my, _mw, _mh) = launcher_modal_rect(1280, 800);
        assert_eq!(launcher_row_at(1280, 800, mx + 30, my + 60), Some(0));
        assert_eq!(launcher_row_at(1280, 800, mx + 30, my + 96), Some(1));
        assert_eq!(launcher_row_at(1280, 800, mx + 30, my + 132), Some(2));
        assert_eq!(launcher_row_at(1280, 800, mx + 30, my + 168), Some(3));
        assert_eq!(launcher_row_at(1280, 800, 10, 10), None);
    }

    #[test]
    fn ctrl_uses_host_fb_only_for_flush() {
        assert!(ctrl_uses_host_fb(CMD_RESOURCE_FLUSH));
        assert!(!ctrl_uses_host_fb(gpu::CMD_GET_DISPLAY_INFO));
        assert!(!ctrl_uses_host_fb(CMD_RESOURCE_CREATE_2D));
        assert!(!ctrl_uses_host_fb(CMD_RESOURCE_UNREF));
        assert!(!ctrl_uses_host_fb(CMD_SET_SCANOUT));
        assert!(!ctrl_uses_host_fb(CMD_TRANSFER_TO_HOST_2D));
        assert!(!ctrl_uses_host_fb(CMD_RESOURCE_ATTACH_BACKING));
        assert!(!ctrl_uses_host_fb(CMD_RESOURCE_DETACH_BACKING));
    }

    #[test]
    fn coalesce_flush_unions_burst_without_blitting() {
        let mut g = Gpu2d::new();
        let ram = Ram(vec![0x77; 128 * 64 * 4]);
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_RESOURCE_CREATE_2D, &[1, FORMAT_B8G8R8X8, 128, 64]),
                &ram,
                None,
            ),
            RESP_OK_NODATA
        );
        assert_eq!(
            run(&mut g, &attach(1, &[(0, 128 * 64 * 4)]), &ram, None),
            RESP_OK_NODATA
        );
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_SET_SCANOUT, &[0, 0, 128, 64, 0, 1]),
                &ram,
                None,
            ),
            RESP_OK_NODATA
        );
        let flushes_before = g.stats.flushes;
        let blit_px_before = g.stats.blit_px;
        let (_, seq_before) = g.take_dirty();
        g.dirty = DirtyRect::EMPTY;

        let mut out = [0u8; DISPLAY_INFO_LEN];
        let f1 = cmd(CMD_RESOURCE_FLUSH, &[10, 5, 20, 10, 1, 0]);
        let f2 = cmd(CMD_RESOURCE_FLUSH, &[40, 20, 15, 12, 1, 0]);
        assert_eq!(g.coalesce_flush(&f1, &mut out), HDR_LEN);
        assert_eq!(u32_at(&out, 0), RESP_OK_NODATA);
        assert_eq!(g.coalesce_flush(&f2, &mut out), HDR_LEN);
        assert_eq!(u32_at(&out, 0), RESP_OK_NODATA);

        assert_eq!(g.stats.flushes, flushes_before + 2);
        assert_eq!(g.stats.blit_px, blit_px_before);
        // Bounding union of (10..30, 5..15) and (40..55, 20..32) = (10..55, 5..32) -> w=45, h=27.
        let expected = DirtyRect {
            x: 10,
            y: 5,
            w: 45,
            h: 27,
        };
        assert_eq!(g.dirty, expected);
        let (pending, seq_after) = g.take_dirty();
        assert_eq!(pending, expected);
        assert_eq!(seq_after, seq_before + 2);
    }

    #[test]
    fn coalesce_flush_rejects_bad_resource_and_rect() {
        let mut g = Gpu2d::new();
        let ram = Ram(vec![0u8; 64 * 64 * 4]);
        assert_eq!(
            run(
                &mut g,
                &cmd(CMD_RESOURCE_CREATE_2D, &[1, FORMAT_B8G8R8X8, 64, 64]),
                &ram,
                None,
            ),
            RESP_OK_NODATA
        );
        let mut out = [0u8; DISPLAY_INFO_LEN];
        // Unknown resource id -> INVALID_RESOURCE_ID.
        let bad_id = cmd(CMD_RESOURCE_FLUSH, &[0, 0, 10, 10, 99, 0]);
        assert_eq!(g.coalesce_flush(&bad_id, &mut out), HDR_LEN);
        assert_eq!(u32_at(&out, 0), RESP_ERR_INVALID_RESOURCE_ID);
        // Out-of-bounds rect -> INVALID_PARAMETER.
        let bad_rect = cmd(CMD_RESOURCE_FLUSH, &[60, 0, 10, 10, 1, 0]);
        assert_eq!(g.coalesce_flush(&bad_rect, &mut out), HDR_LEN);
        assert_eq!(u32_at(&out, 0), RESP_ERR_INVALID_PARAMETER);
        assert_eq!(g.stats.flushes, 0);
    }

    #[test]
    fn render_panic_banner_paints_header_and_wrapped_text() {
        let mut pixels = vec![0u8; 640 * 240 * 4];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut pixels,
            width: 640,
            height: 240,
            pitch: 640 * 4,
        };
        let written = render_panic_banner(
            &mut fb,
            "=== HVOS KERNEL PANIC ===",
            Some("at crates/kernel/src/main.rs:300:5"),
            "HVOS_PANIC_FB_SMOKE_TEST: intentional panic\nsecond line of details",
            "System halted. Serial COM1 + flight recorder dumped if attached.",
        );
        assert!(
            written > 10_000,
            "expected full panic banner pixels, got {written}"
        );
        // Top-left header pixel must be dark crimson (0x008B_0000 in little-endian BGRX).
        assert_eq!(&pixels[0..4], &0x008B_0000u32.to_le_bytes());
        // Check that bright white text pixels (0x00FF_FFFF) were painted inside the header and body.
        let white_px = pixels
            .chunks_exact(4)
            .filter(|px| *px == 0x00FF_FFFFu32.to_le_bytes())
            .count();
        assert!(
            white_px > 200,
            "expected white glyph pixels, got {white_px}"
        );
    }

    #[test]
    fn early_fb_console_mirrors_lines_below_status_bar() {
        let mut pixels = vec![0u8; 640 * 240 * 4];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut pixels,
            width: 640,
            height: 240,
            pitch: 640 * 4,
        };
        let mut con = EarlyFbConsole::new();
        let w1 = con.write_line(
            &mut fb,
            "[sec] spec: ibpb=1 auto_ibrs=1 stibp=1 smt=1",
            0x00E2_E8F0,
        );
        let w2 = con.write_line(
            &mut fb,
            "[nvme] skipped (cmdline hvos_no_nvme=1)",
            0x00FA_CC15,
        );
        assert!(w1 > 1000 && w2 > 100);
        // Top status bar region (row 0..BAR_H) must remain untouched (still zero).
        assert!(pixels[..(BAR_H as usize * 640 * 4)].iter().all(|&b| b == 0));
    }

    #[test]
    fn early_fb_console_streams_dom0_echo_backspace_and_scrolls() {
        // 640x240 -> vis_cols = (640-24)/8 = 77, vis_rows = (240-70)/20 = 8.
        let mut pixels = vec![0u8; 640 * 240 * 4];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut pixels,
            width: 640,
            height: 240,
            pitch: 640 * 4,
        };
        let mut con = EarlyFbConsole::new();
        con.write_line(&mut fb, "[xhci] kbd slot=1 port=5", 0x00E2_E8F0);
        assert_eq!(con.cursor_pos(), (1, 0));

        // Stream prompt + single-char USB HID echo + backspace ("\x08 \x08") + Enter.
        let w_prompt = con.write_bytes(&mut fb, b"dom0> ", 0x00F8_FAFC);
        assert!(w_prompt > 0);
        assert_eq!(con.cursor_pos(), (1, 6));
        con.write_bytes(&mut fb, b"m", 0x00F8_FAFC);
        con.write_bytes(&mut fb, b"e", 0x00F8_FAFC);
        con.write_bytes(&mut fb, b"x", 0x00F8_FAFC);
        con.write_bytes(&mut fb, b"\x08 \x08", 0x00F8_FAFC);
        con.write_bytes(&mut fb, b"m", 0x00F8_FAFC);
        assert_eq!(con.row_text(1), b"dom0> mem");
        assert_eq!(con.cursor_pos(), (1, 9));

        con.write_bytes(&mut fb, b"\r\nmem: free=12345 total=67890\n", 0x00F8_FAFC);
        assert_eq!(con.row_text(2), b"mem: free=12345 total=67890");
        assert_eq!(con.cursor_pos(), (3, 0));

        // Push enough lines to force smooth upward scrolling past vis_rows = 8.
        for i in 0..10u32 {
            let line = alloc::format!("line-{i:02} padding-text-for-scroll-clear");
            con.write_line(&mut fb, &line, 0x00E2_E8F0);
        }
        assert!(con.scroll_count() >= 5);
        // Latest line must sit on row 6 (row 7 is the fresh prompt/cursor row).
        assert_eq!(con.cursor_pos(), (7, 0));
        assert_eq!(con.row_text(6), b"line-09 padding-text-for-scroll-clear");
        // Verify shorter line after scroll erases previous trailing pixels cleanly.
        con.write_bytes(&mut fb, b"dom0> ", 0x00F8_FAFC);
        assert_eq!(con.row_text(7), b"dom0> ");
        // Top status bar region must remain untouched across scrolling.
        assert!(pixels[..(BAR_H as usize * 640 * 4)].iter().all(|&b| b == 0));
    }

    #[test]
    fn early_fb_console_invalidate_repaints_after_guest_graphics() {
        let mut pixels = vec![0u8; 640 * 240 * 4];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut pixels,
            width: 640,
            height: 240,
            pitch: 640 * 4,
        };
        let mut con = EarlyFbConsole::new();
        con.write_bytes(&mut fb, b"dom0> sys-info\r\n", 0x00F8_FAFC);
        let sum_before = checksum_rows(&fb, BAR_H);

        // Simulate a graphical guest painting bright green across y >= BAR_H.
        for px in fb.pixels[(BAR_H as usize * 640 * 4)..].chunks_exact_mut(4) {
            px.copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        }
        assert_ne!(checksum_rows(&fb, BAR_H), sum_before);

        // Returning to dom0 invalidates and repaints the exact console view.
        con.invalidate();
        let repainted = con.write_bytes(&mut fb, b"", 0x00F8_FAFC);
        assert!(repainted > 10_000);
        assert_eq!(checksum_rows(&fb, BAR_H), sum_before);
        // Top bar rows 0..BAR_H remain untouched.
        assert!(pixels[..(BAR_H as usize * 640 * 4)].iter().all(|&b| b == 0));
    }

    #[test]
    fn early_fb_console_deferred_wrap_and_midline_write_line() {
        // 320x160 -> vis_cols = (320-24)/8 = 37, vis_rows = (160-70)/20 = 4.
        let mut pixels = vec![0u8; 320 * 160 * 4];
        let mut fb = HostFb {
            shadow: None,
            write_only_vram: false,
            scale: 1,
            dst_x: 0,
            dst_y: 0,
            pixels: &mut pixels,
            width: 320,
            height: 160,
            pitch: 320 * 4,
        };
        let mut con = EarlyFbConsole::new();
        // Exact 37-char line followed by '\n' must NOT insert an extra blank line.
        let exact = [b'A'; 37];
        con.write_bytes(&mut fb, &exact, 0x00F8_FAFC);
        con.write_bytes(&mut fb, b"\nB", 0x00F8_FAFC);
        assert_eq!(con.row_text(0), &exact);
        assert_eq!(con.row_text(1), b"B");
        // Calling write_line while cursor is mid-line (col > 0) must advance to a fresh row.
        con.write_line(&mut fb, "[nvme] warn", 0x00FA_CC15);
        assert_eq!(con.row_text(1), b"B");
        assert_eq!(con.row_text(2), b"[nvme] warn");
        assert_eq!(con.cursor_pos(), (3, 0));
    }

    #[test]
    fn high_res_tabbed_viewport_not_fullscreen_and_wide_blits_past_2048px() {
        // 1440p tabbed viewport (8, 40, 2544, 1392) with border must NOT take fullscreen path.
        let vp_1440p = ScanoutViewport {
            x: 8,
            y: 40,
            w: 2544,
            h: 1392,
            border_argb: 0xFF06_B6D4,
            visible: true,
        };
        assert!(vp_1440p.is_valid());
        assert!(!vp_1440p.is_fullscreen());
        assert!(ScanoutViewport::FULL.is_fullscreen());

        // 5K ultrawide viewport (5104x1392) is also valid (MAX_DIM >= 8192).
        let vp_5k = ScanoutViewport {
            x: 8,
            y: 40,
            w: 5104,
            h: 1392,
            border_argb: 0xFF06_B6D4,
            visible: true,
        };
        assert!(vp_5k.is_valid());
        assert!(!vp_5k.is_fullscreen());

        // Blit a 2544x2 resource into a 2560x48 framebuffer at (8, 40): verifies both >ROW_PX
        // horizontal strip chunking and that rows 0..32 (top bar) are never overwritten.
        let w = 2544u32;
        let h = 2u32;
        let mut guest = vec![0u8; (w * h * 4) as usize];
        for x in 0..w as usize {
            let color = (0x0010_0000u32 + x as u32).to_le_bytes();
            guest[x * 4..x * 4 + 4].copy_from_slice(&color);
            guest[(w as usize + x) * 4..(w as usize + x) * 4 + 4].copy_from_slice(&color);
        }
        let ram = Ram(guest);
        let mut g = Gpu2d::new();
        g.viewport = ScanoutViewport {
            x: 8,
            y: 40,
            w,
            h,
            border_argb: 0xFF06_B6D4,
            visible: true,
        };
        run(
            &mut g,
            &cmd(CMD_RESOURCE_CREATE_2D, &[1, FORMAT_B8G8R8X8, w, h]),
            &ram,
            None,
        );
        run(&mut g, &attach(1, &[(0, w * h * 4)]), &ram, None);
        run(
            &mut g,
            &cmd(CMD_SET_SCANOUT, &[0, 0, w, h, 0, 1]),
            &ram,
            None,
        );

        let fb_w = 2560usize;
        let fb_h = 48usize;
        let mut px = vec![0u8; fb_w * fb_h * 4];
        {
            let mut fb = HostFb {
                shadow: None,
                write_only_vram: false,
                scale: 1,
                dst_x: 0,
                dst_y: 0,
                pixels: &mut px,
                width: fb_w as u32,
                height: fb_h as u32,
                pitch: (fb_w * 4) as u32,
            };
            run(
                &mut g,
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, w, h, 1, 0]),
                &ram,
                Some(&mut fb),
            );
        }
        assert_eq!(g.stats.tiled_px, (w * h) as u64);
        let at = |buf: &[u8], x: usize, y: usize| {
            u32::from_le_bytes(buf[(y * fb_w + x) * 4..][..4].try_into().unwrap())
        };
        // Top bar rows 0..32 untouched.
        assert!(px[..(32 * fb_w * 4)].iter().all(|&b| b == 0));
        // Trust border drawn above viewport (y = 36..40).
        assert_eq!(at(&px, 8, 36), 0x0006_B6D4);
        // Pixels past 1024 and 2048 all landed accurately.
        assert_eq!(at(&px, 8, 40), 0x0010_0000);
        assert_eq!(at(&px, 8 + 1024, 40), 0x0010_0000 + 1024);
        assert_eq!(at(&px, 8 + 2048, 40), 0x0010_0000 + 2048);
        assert_eq!(at(&px, 8 + 2543, 41), 0x0010_0000 + 2543);

        // Scaled path (e.g. Split mode) also handles >ROW_PX scanout cleanly.
        g.viewport = ScanoutViewport {
            x: 8,
            y: 40,
            w: 1200,
            h: 2,
            border_argb: 0xFF06_B6D4,
            visible: true,
        };
        g.mark_full_dirty();
        let before = g.stats.tiled_px;
        {
            let mut fb = HostFb {
                shadow: None,
                write_only_vram: false,
                scale: 1,
                dst_x: 0,
                dst_y: 0,
                pixels: &mut px,
                width: fb_w as u32,
                height: fb_h as u32,
                pitch: (fb_w * 4) as u32,
            };
            run(
                &mut g,
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, w, h, 1, 0]),
                &ram,
                Some(&mut fb),
            );
        }
        assert!(g.stats.tiled_px > before);
        // Rightmost scaled pixel samples near x = 2543 (past 2048).
        assert!(at(&px, 8 + 1199, 40) >= 0x0010_0000 + 2500);
    }

    #[test]
    fn shadow_buffer_diffs_without_reading_vram_and_updates_changed_spans_only() {
        let mut g = Gpu2d::new();
        let (w, h) = (64u32, 32u32);
        let mut guest = vec![0x22u8; (w * h * 4) as usize];
        let mut out = [0u8; DISPLAY_INFO_LEN];
        g.handle_ctrl(
            &cmd(CMD_RESOURCE_CREATE_2D, &[1, FORMAT_B8G8R8X8, w, h]),
            &Ram(guest.clone()),
            None,
            &mut out,
        );
        let mut att = vec![];
        att.extend_from_slice(&1u32.to_le_bytes());
        att.extend_from_slice(&1u32.to_le_bytes());
        att.extend_from_slice(&0u64.to_le_bytes());
        att.extend_from_slice(&((w * h * 4) as u32).to_le_bytes());
        att.extend_from_slice(&0u32.to_le_bytes());
        let mut att_req = Vec::with_capacity(HDR_LEN + att.len());
        att_req.extend_from_slice(&CMD_RESOURCE_ATTACH_BACKING.to_le_bytes());
        att_req.extend_from_slice(&[0u8; HDR_LEN - 4]);
        att_req.extend_from_slice(&att);
        g.handle_ctrl(&att_req, &Ram(guest.clone()), None, &mut out);
        g.handle_ctrl(
            &cmd(CMD_SET_SCANOUT, &[0, 0, w, h, 0, 1]),
            &Ram(guest.clone()),
            None,
            &mut out,
        );
        g.viewport = ScanoutViewport {
            x: 8,
            y: 40,
            w,
            h,
            border_argb: 0xFF06_B6D4,
            visible: true,
        };

        // Simulate a 4K-wide hardware pitch (256px stride) with a smaller 128x96 effective view
        // backed by a compact 128x96 RAM shadow buffer.
        let (ew, eh, pitch) = (128u32, 96u32, 256u32 * 4);
        let mut vram = vec![0u8; (pitch * eh) as usize];
        let mut shadow = vec![0u8; (ew * eh * 4) as usize];
        {
            let mut fb = HostFb {
                pixels: &mut vram,
                shadow: Some(&mut shadow),
                width: ew,
                height: eh,
                pitch,
                write_only_vram: true,
                scale: 1,
                dst_x: 0,
                dst_y: 0,
            };
            g.handle_ctrl(
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, w, h, 1, 0]),
                &Ram(guest.clone()),
                Some(&mut fb),
                &mut out,
            );
        }
        assert_eq!(g.stats.actual_blitted_px, (w * h) as u64);

        // Poison VRAM with sentinel bytes while leaving `shadow` intact: if `blit_tiled` ever
        // read from VRAM instead of `shadow`, the identical second flush would re-blit!
        vram.fill(0xEE);
        let before = g.stats.actual_blitted_px;
        {
            let mut fb = HostFb {
                pixels: &mut vram,
                shadow: Some(&mut shadow),
                width: ew,
                height: eh,
                pitch,
                write_only_vram: true,
                scale: 1,
                dst_x: 0,
                dst_y: 0,
            };
            g.handle_ctrl(
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, w, h, 1, 0]),
                &Ram(guest.clone()),
                Some(&mut fb),
                &mut out,
            );
        }
        assert_eq!(
            g.stats.actual_blitted_px, before,
            "identical frame must skip VRAM via shadow without reading VRAM"
        );
        // Now mutate a single 4-pixel span at (10..14, 5): only those 4 pixels should be written.
        for x in 10..14usize {
            let o = (5 * w as usize + x) * 4;
            guest[o..o + 4].copy_from_slice(&0x00AA_BBCCu32.to_le_bytes());
        }
        {
            let mut fb = HostFb {
                pixels: &mut vram,
                shadow: Some(&mut shadow),
                width: ew,
                height: eh,
                pitch,
                write_only_vram: true,
                scale: 1,
                dst_x: 0,
                dst_y: 0,
            };
            g.handle_ctrl(
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, w, h, 1, 0]),
                &Ram(guest),
                Some(&mut fb),
                &mut out,
            );
        }
        assert_eq!(g.stats.actual_blitted_px, before + 4);
        let voff = (40 + 5) * pitch as usize + (8 + 10) * 4;
        assert_eq!(&vram[voff..voff + 4], &0x00AA_BBCCu32.to_le_bytes());
        // Neighboring pixel (x=9) stayed untouched (0xEE sentinel) proving span-narrowed WC writes.
        assert_eq!(&vram[voff - 4..voff], &[0xEE; 4]);
    }

    #[test]
    fn integer_scale_2x_and_3x_centered_dirty_spans_and_cursor() {
        // Test 3x integer scaling (e.g. 1280x720 -> 3840x2160) with horizontal centering remainder:
        // logical 32x24 scaled 3x = 96x72 inside raw 104x80 (dst=(4, 4)).
        let (ew, eh) = (32u32, 24u32);
        let (raw_w, raw_h) = (104u32, 80u32);
        let pitch = raw_w * 4;
        let (scale, dst_x, dst_y) = (3u32, 4u32, 4u32);

        let mut g = Gpu2d::new();
        let mut out = [0u8; DISPLAY_INFO_LEN];
        let (w, h) = (16u32, 12u32);
        let mut guest = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let o = (y * w as usize + x) * 4;
                let rgb = 0x0010_0000 | ((y as u32) << 8) | (x as u32);
                guest[o..o + 4].copy_from_slice(&rgb.to_le_bytes());
            }
        }
        g.handle_ctrl(
            &cmd(CMD_RESOURCE_CREATE_2D, &[1, FORMAT_B8G8R8X8, w, h]),
            &Ram(guest.clone()),
            None,
            &mut out,
        );
        let mut att = Vec::new();
        att.extend_from_slice(&1u32.to_le_bytes());
        att.extend_from_slice(&1u32.to_le_bytes());
        att.extend_from_slice(&0u64.to_le_bytes());
        att.extend_from_slice(&(guest.len() as u32).to_le_bytes());
        att.extend_from_slice(&0u32.to_le_bytes());
        let mut att_req = Vec::with_capacity(HDR_LEN + att.len());
        att_req.extend_from_slice(&CMD_RESOURCE_ATTACH_BACKING.to_le_bytes());
        att_req.extend_from_slice(&[0u8; HDR_LEN - 4]);
        att_req.extend_from_slice(&att);
        g.handle_ctrl(&att_req, &Ram(guest.clone()), None, &mut out);
        g.handle_ctrl(
            &cmd(CMD_SET_SCANOUT, &[0, 0, w, h, 0, 1]),
            &Ram(guest.clone()),
            None,
            &mut out,
        );
        g.viewport = ScanoutViewport {
            x: 4,
            y: 4,
            w,
            h,
            border_argb: 0,
            visible: true,
        };

        let mut vram = vec![0xEEu8; (pitch * raw_h) as usize];
        let mut shadow = vec![0u8; (ew * eh * 4) as usize];
        {
            let mut fb = HostFb {
                pixels: &mut vram,
                shadow: Some(&mut shadow),
                width: ew,
                height: eh,
                pitch,
                write_only_vram: true,
                scale,
                dst_x,
                dst_y,
            };
            g.handle_ctrl(
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, w, h, 1, 0]),
                &Ram(guest.clone()),
                Some(&mut fb),
                &mut out,
            );
        }
        // Verify a logical pixel (vp.x+5, vp.y+3) expanded into exact 3x3 block at
        // (dst_x + 9*3, dst_y + 7*3) = (31, 25)..(34, 28) while margins kept 0xEE.
        let expected = (0x0010_0000u32 | (3 << 8) | 5).to_le_bytes();
        for sy in 0..3usize {
            for sx in 0..3usize {
                let py = dst_y as usize + (4 + 3) * 3 + sy;
                let px = dst_x as usize + (4 + 5) * 3 + sx;
                let off = py * pitch as usize + px * 4;
                assert_eq!(&vram[off..off + 4], &expected);
            }
        }
        assert_eq!(&vram[0..4], &[0xEE; 4]); // top-left margin outside dst=(4,4) untouched

        // Poison VRAM and mutate only 3 pixels (odd length to test odd-tail 3x path) on row 2.
        vram.fill(0xCC);
        for x in 3..6usize {
            let o = (2 * w as usize + x) * 4;
            guest[o..o + 4].copy_from_slice(&0x0055_AAFFu32.to_le_bytes());
        }
        let before = g.stats.actual_blitted_px;
        {
            let mut fb = HostFb {
                pixels: &mut vram,
                shadow: Some(&mut shadow),
                width: ew,
                height: eh,
                pitch,
                write_only_vram: true,
                scale,
                dst_x,
                dst_y,
            };
            g.handle_ctrl(
                &cmd(CMD_RESOURCE_FLUSH, &[0, 0, w, h, 1, 0]),
                &Ram(guest),
                Some(&mut fb),
                &mut out,
            );
        }
        assert_eq!(g.stats.actual_blitted_px, before + 3);
        for lx in 3..6usize {
            for sy in 0..3usize {
                for sx in 0..3usize {
                    let py = dst_y as usize + (4 + 2) * 3 + sy;
                    let px = dst_x as usize + (4 + lx) * 3 + sx;
                    let off = py * pitch as usize + px * 4;
                    assert_eq!(&vram[off..off + 4], &0x0055_AAFFu32.to_le_bytes());
                }
            }
        }
        // Unchanged neighbor at lx=2 stayed poisoned 0xCC (zero over-blitting, zero VRAM reads).
        let neigh_off = (dst_y as usize + 6 * 3) * pitch as usize + (dst_x as usize + 6 * 3) * 4;
        assert_eq!(&vram[neigh_off..neigh_off + 4], &[0xCC; 4]);

        // CursorOverlay at 3x reads shadow (not poisoned VRAM), scales sprite 3x3, and lifts cleanly.
        let mut cur = CursorOverlay::new();
        let mut fb = HostFb {
            pixels: &mut vram,
            shadow: Some(&mut shadow),
            width: ew,
            height: eh,
            pitch,
            write_only_vram: true,
            scale,
            dst_x,
            dst_y,
        };
        fb.flush_shadow_to_vram();
        let sum_clean = checksum_rows(&fb, 0);
        cur.move_to(&mut fb, 5, 5);
        assert_ne!(checksum_rows(&fb, 0), sum_clean);
        // Hotspot (5,5) is 'W' -> entire 3x3 physical block must be CURSOR_WHITE.
        for sy in 0..3usize {
            for sx in 0..3usize {
                let off = (dst_y as usize + 5 * 3 + sy) * pitch as usize
                    + (dst_x as usize + 5 * 3 + sx) * 4;
                assert_eq!(&fb.pixels[off..off + 4], &CURSOR_WHITE.to_le_bytes());
            }
        }
        cur.hide(&mut fb);
        assert_eq!(checksum_rows(&fb, 0), sum_clean);

        // Verify 2x scaling with non-8-byte-aligned starting pixel (`x=1`) and shadow flush.
        let (raw2_w, raw2_h) = (64u32, 48u32);
        let mut vram2 = vec![0u8; (raw2_w * raw2_h * 4) as usize];
        let mut fb2 = HostFb {
            pixels: &mut vram2,
            shadow: Some(&mut shadow),
            width: ew,
            height: eh,
            pitch: raw2_w * 4,
            write_only_vram: true,
            scale: 2,
            dst_x: 0,
            dst_y: 0,
        };
        fb2.flush_shadow_to_vram();
        for sy in 0..2usize {
            for sx in 0..2usize {
                let off = ((4 + 2) * 2 + sy) * (raw2_w as usize * 4) + ((4 + 4) * 2 + sx) * 4;
                assert_eq!(&fb2.pixels[off..off + 4], &0x0055_AAFFu32.to_le_bytes());
            }
        }
    }
}
