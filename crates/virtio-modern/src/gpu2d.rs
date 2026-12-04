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
pub const MAX_BACKING_ENTRIES: u32 = 8192;
/// Largest width/height of a resource, in pixels.
pub const MAX_DIM: u32 = 4096;
/// Largest request the device reads (header + ATTACH_BACKING with `MAX_BACKING_ENTRIES`).
pub const MAX_REQ_LEN: usize = HDR_LEN + 8 + MAX_BACKING_ENTRIES as usize * 16;
/// Widest row (in pixels) one flush blits; wider resources are clamped.
const ROW_PX: usize = 2048;

/// Guest RAM read access (implemented by the hypervisor's `GuestRam`).
pub trait GuestMem {
    /// Fill `out` from guest-physical `gpa`; `None` if any byte is not guest RAM.
    fn read(&self, gpa: u64, out: &mut [u8]) -> Option<()>;
}

/// The host framebuffer as 32bpp BGRX pixels.
pub struct HostFb<'a> {
    pub pixels: &'a mut [u8],
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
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

    /// True when flushes take the unscaled full-screen path.
    pub fn is_fullscreen(&self) -> bool {
        self.w >= FULL_W && self.h >= FULL_H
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
}

const FNV_BASIS: u32 = 0x811c_9dc5;

/// 2D device state: resource table and the single scanout.
pub struct Gpu2d {
    resources: Vec<Resource>,
    scanout_res: u32,
    scanout: Rect,
    pub viewport: ScanoutViewport,
    pub stats: Stats,
}

impl Default for Gpu2d {
    fn default() -> Self {
        Self::new()
    }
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
            stats: Stats {
                flushes: 0,
                transfers: 0,
                blit_px: 0,
                nonzero_px: 0,
                checksum: FNV_BASIS,
                tiled_px: 0,
            },
        }
    }

    /// Drop every resource and the scanout (device reset); statistics are kept.
    pub fn reset(&mut self) {
        self.resources = Vec::new();
        self.scanout_res = 0;
        self.scanout = Rect::default();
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
        if !vp.visible || !vp.is_fullscreen() {
            if vp.visible
                && !r.backing.is_empty()
                && let Some(vis) = rect.intersect(&self.scanout)
            {
                blit_tiled(r, &vis, &self.scanout, &vp, mem, fb, &mut stats);
            }
            self.stats = stats;
            return RESP_OK_NODATA;
        }
        if let Some(vis) = rect.intersect(&self.scanout)
            && !r.backing.is_empty()
        {
            blit(r, &vis, &self.scanout, mem, fb, &mut stats);
        }
        self.stats = stats;
        RESP_OK_NODATA
    }
}

/// Nearest-neighbour scale the scanout into `vp` on the host framebuffer and draw the trust
/// border just outside it. Only destination pixels whose source pixel lies in `vis` (resource
/// coordinates) are rewritten, so a partial flush costs a partial redraw; everything is clipped
/// to the host framebuffer and nothing outside `vp` plus its border is touched.
fn blit_tiled(
    r: &Resource,
    vis: &Rect,
    scanout: &Rect,
    vp: &ScanoutViewport,
    mem: &dyn GuestMem,
    mut fb: Option<&mut HostFb>,
    stats: &mut Stats,
) {
    let (sw, sh) = (scanout.w as u64, scanout.h as u64);
    let (vw, vh) = (vp.w as u64, vp.h as u64);
    if sw == 0 || sh == 0 || sw as usize > ROW_PX {
        return;
    }
    let (max_w, max_h) = match fb.as_deref() {
        Some(f) => (f.width as u64, f.height as u64),
        None => (u64::MAX, u64::MAX),
    };
    if let Some(f) = fb.as_deref_mut() {
        draw_border(f, vp);
    }
    let mut row = [0u8; ROW_PX * 4];
    let buf = &mut row[..sw as usize * 4];
    for dy in 0..vh {
        let hy = vp.y as u64 + dy;
        if hy >= max_h {
            break;
        }
        let sy = scanout.y as u64 + dy * sh / vh;
        if sy < vis.y as u64 || sy >= vis.y as u64 + vis.h as u64 {
            continue;
        }
        let src = sy * r.stride() + scanout.x as u64 * 4;
        if r.read(mem, src, buf).is_none() {
            continue; // unreadable guest page: skip the row
        }
        for dx in 0..vw {
            let hx = vp.x as u64 + dx;
            if hx >= max_w {
                break;
            }
            let sxo = dx * sw / vw;
            let sx = scanout.x as u64 + sxo;
            if sx < vis.x as u64 || sx >= vis.x as u64 + vis.w as u64 {
                continue;
            }
            let rgb = u32_at(buf, sxo as usize * 4) & 0x00FF_FFFF;
            stats.blit_px += 1;
            stats.tiled_px += 1;
            if rgb != 0 {
                stats.nonzero_px += 1;
            }
            stats.checksum = (stats.checksum ^ rgb).wrapping_mul(0x0100_0193);
            if let Some(f) = fb.as_deref_mut() {
                let dst = hy as usize * f.pitch as usize + hx as usize * 4;
                if let Some(d) = f.pixels.get_mut(dst..dst + 4) {
                    d.copy_from_slice(&rgb.to_le_bytes());
                }
            }
        }
    }
}

/// Fill the `BORDER_PX` frame around the viewport rectangle (clipped to the host fb).
fn draw_border(f: &mut HostFb, vp: &ScanoutViewport) {
    let color = (vp.border_argb & 0x00FF_FFFF).to_le_bytes();
    let b = BORDER_PX as i64;
    let (x0, y0) = (vp.x as i64 - b, vp.y as i64 - b);
    let (x1, y1) = (vp.x as i64 + vp.w as i64 + b, vp.y as i64 + vp.h as i64 + b);
    for y in y0.max(0)..y1.min(f.height as i64) {
        let inner_row = y >= vp.y as i64 && y < vp.y as i64 + vp.h as i64;
        for x in x0.max(0)..x1.min(f.width as i64) {
            let inner = inner_row && x >= vp.x as i64 && x < vp.x as i64 + vp.w as i64;
            if inner {
                continue;
            }
            let dst = y as usize * f.pitch as usize + x as usize * 4;
            if let Some(d) = f.pixels.get_mut(dst..dst + 4) {
                d.copy_from_slice(&color);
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
    let cols = (vis.w.min(max_w - hx) as usize).min(ROW_PX);
    let rows = vis.h.min(max_h - hy);
    let mut row = [0u8; ROW_PX * 4];
    for dy in 0..rows {
        let src = (vis.y + dy) as u64 * r.stride() + vis.x as u64 * 4;
        let buf = &mut row[..cols * 4];
        if r.read(mem, src, buf).is_none() {
            continue; // unreadable guest page: skip the row
        }
        for px in buf.chunks_exact(4) {
            let rgb = u32_at(px, 0) & 0x00FF_FFFF;
            stats.blit_px += 1;
            if rgb != 0 {
                stats.nonzero_px += 1;
            }
            stats.checksum = (stats.checksum ^ rgb).wrapping_mul(0x0100_0193);
        }
        if let Some(f) = fb.as_deref_mut() {
            let dst = (hy + dy) as usize * f.pitch as usize + hx as usize * 4;
            if let Some(d) = f.pixels.get_mut(dst..dst + cols * 4) {
                d.copy_from_slice(buf);
            }
        }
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
}
