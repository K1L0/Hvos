# Batch 16 reference — Multi-Window Framebuffer Compositor & Focus-Routed Input

## Frozen markers
Every gate checks for fixed marker strings printed to ttyS0 by the guest or `dom0` shell:
  HVOS_COMP_VIEWPORT_OK (16.0) printed after a domain viewport `(x, y, w, h)` + colored trust border blits cleanly into a sub-rectangle of the host Limine framebuffer without touching outside pixels
  HVOS_COMP_MULTI_OK    (16.1) printed after two concurrent graphical domains (`domA` left pane, `domB` right pane) composite simultaneously onto the `1280x800` framebuffer with zero overlap corruption
  HVOS_COMP_FOCUS_OK    (16.2) printed after `dom0` switches active input focus between domains (`win-focus <id>`) and routes a synthetic `virtio-input` key sequence exclusively to the focused domain
  HVOS_COMP_APP_GUI_OK  (16.3) printed after `vm-app-gui` runs two isolated containerized GUI apps side-by-side (`app-gfx.img` + `app-hello.img`/console or dual GUI panes) and tears both down with zero leaked frames

## Architecture notes
- **Per-Domain Scanout Viewport (16.0):** Extends `fb.rs` and `gpu2d.rs` with a per-domain `ScanoutViewport { x: u32, y: u32, w: u32, h: u32, border_argb: u32, visible: bool }`. When `visible == true`, `RESOURCE_FLUSH` scales/clips the guest's `1280x800` (or native) scanout into `(x, y, w, h)` on the host Limine framebuffer (`1280x800x32` BGRX) and draws a 4px trust-domain border (`border_argb`) around the frame.
- **Concurrent Multi-VM Compositing (16.1):** `dom0` maintains a lightweight window table (`MAX_WINDOWS = 4`) mapping `dom_id -> ScanoutViewport`. Two graphical microVMs can run concurrently under the preemptive scheduler, each blitting to its assigned screen tile (e.g., left `0..640` and right `640..1280`).
- **Focus-Routed `virtio-input` (16.2):** Tracks `focused_dom_id` in the compositor state. Input injection (and `win-focus <dom_id>` in `dom0>`) delivers `virtio_input_event` packets only to the `virtio-input` device belonging to `focused_dom_id`, leaving unfocused domains untouched.
- **Containerized Side-by-Side GUI Launcher (`vm-app-gui`, 16.3):** `dom0>` command `vm-app-gui` boots two isolated Linux microVMs concurrently with distinct trust border colors (`0x0022AAFF` blue left pane running `app-gfx.img`, `0x0000A86B` emerald right pane running `app-gfx-alt.img`; brighter `0x0099DDFF` / `0x0066FFB8` while that pane has focus), composites both windows side-by-side on the host framebuffer, tests focus switching, and destroys both domains cleanly on exit.

## Batch 16 dom0 commands and ABI
- `win-layout tile|full`: one-shot; `tile` makes the next `vm-gfx` guest use viewport (40, 60, 580, 680) with blue border `0x0022AAFF` (applied after `DomCreate`), `full` restores the unscaled 1280x800 blit.
- `win-focus <dom_id|none>`: `Hc::DomSetFocus = 34` op `FOCUS_SET`; `none` clears focus (`FOCUS_NONE` = u32::MAX).
- `vm-gfx-dual`: two `gfx` guests, left (20, 60, 600, 680) blue `0x0022AAFF`, right (660, 60, 600, 680) amber `0x00FF8800`; interleaved via `DomUnpause` slices; per-domain flushed-pixel count read with `VIEWPORT_QUERY`. Borders are 4 px outside the rects (16..624 and 656..1264), so panes never overlap.
- `vm-focus-test`: two guests, `FOCUS_SET` + `FOCUS_INJECT` deliver the 4-event key sequence only to the focused domain; `FOCUS_QUERY` verifies the other received none. Prints `HVOS_COMP_FOCUS_OK`.
- `vm-app-gui`: `vm-gfx-dual` layout with `app-gfx.img` left (blue) and `app-gfx-alt.img` right (emerald `0x0000A86B`), focus-highlighted borders, both destroyed on exit; `mem` free frames identical before and after.
- Hypercalls: `Hc::DomSetViewport = 33` (flags bit0 visible, bit1 `VIEWPORT_QUERY`), `Hc::DomSetFocus = 34`; see docs/ABI.md.
- Regression: `scripts/gate-16.4.sh` runs p151, p153, p160-p163 three at a time against one ISO.

## Batch 17: status bar, click-to-focus, desktop (cards 17.0-17.3)
- Top status bar (`win-bar`, `Hc::DomSetFocus` op `FOCUS_DRAW_BAR = 4`): rows `0..36` of the host framebuffer; tiled viewports must start at `y >= 44` (`BAR_GUARD_Y`). `FOCUS_FB_SUM = 5` checksums rows `rdi..height` to prove nothing below the bar changes. Badges `[F1] dN: left` / `[F2] dN: right` use the pane trust colours; the focused one is brighter.
- Focus changes now also come from the host: `F1` / `F2` / `Alt+Tab` (consumed by dom0, never forwarded) and click-to-focus (a left press inside an unfocused window's viewport focuses it, then is delivered). Pointer coordinates go through `screen_to_viewport_abs` into the focused domain via `Hc::DomSendInput = 35`.
- `vm-desktop`: bar + `app-gfx.img` left (20, 48, 600, 700) blue and `app-gfx-alt.img` right (660, 48, 600, 700) emerald, border repaint on each focus change. See docs/DESKTOP.md.
- `scripts/gate-17.4.sh` runs the Batch 16-17 regressions (p160, p163, p170-p173) three at a time.

## Batch 18: cursor overlay and live desktop (cards 18.0-18.3)
- `CursorOverlay` (`crates/virtio-modern/src/gpu2d.rs`, 12x19 arrow, fixed 228-px backing, edge-clipped) is held in one static in `crates/kernel/src/fb.rs`. `Hc::DomSetFocus` op `FOCUS_DRAW_CURSOR = 6`: rdi = `(cy << 16) | cx`, rdx = 1 show/move, 0 hide; returns 0, `NoEnt` without a host fb.
- `fb::with_host_fb` automatically lifts the cursor (restores backing pixels) before its closure and re-composites it after, so flushes and bar draws never overwrite or capture sprite pixels. `FOCUS_FB_SUM` reads via `with_host_fb_raw` (no lift) and so includes the sprite while shown; hide it first for a clean checksum.
- `win-cursor-test` prints `HVOS_CURSOR_SPRITE_OK`; `vm-desktop-live [--ticks N | --self-test]` (docs/LIVE_DESKTOP.md) runs the persistent desktop; `Ctrl+Alt+Q` exits.
- `scripts/gate-18.4.sh` runs the Batch 17-18 regressions (p170, p173, p180-p183) three at a time.

## Batch 19: terminal windows (cards 19.1-19.3)
- `/bin/hvos-fbterm` draws into a DRM dumb buffer on the per-domain virtio-gpu and calls `DIRTYFB`, so the existing viewport/`RESOURCE_FLUSH` path scales it into its tile with the trust border; nothing new in the compositor. dom0 uses the per-domain flushed-pixel count (`VIEWPORT_QUERY`) to know a terminal is listening and that typing changed the screen (`vm-fbterm-render-test`, `vm-fbterm-shell-test`).
- `vm-term-desktop [--self-test]` places two such terminals at the `vm-desktop` tiles with focus-highlighted borders. See docs/GUI_TERM.md.
- `scripts/gate-19.4.sh` runs the Batch 18-19 regressions (p180, p183, p190-p193) three at a time.

## Batch 20: networked desktop (cards 20.0-20.3)
- No compositor ABI change. `vm-net-desktop` places two `hvos-fbterm` panes at the `vm-desktop` tiles (left (20, 48, 600, 700), right (660, 48, 600, 700)) under the status bar and cursor sprite, exactly like `vm-term-desktop`; the networking runs in dom0 (`NetFabric` pumps `Hc::DomNetIo = 36` frames through the `NetSwitch` each slice). The interactive mode (no `--self-test`) is only smoke-tested. See docs/NET.md and docs/GUI_TERM.md.

## Batch 23: responsive pane geometry (card 23.2)
- `desktop_pane_rects(fb_w, fb_h)` in shell.rs: 1280x800 keeps the fixed desktop tiles; larger framebuffers get two equal panes below the status bar, 20 px outer margins, width/height rounded down to multiples of 4 (1920x1080: (20, 48, 928, 1012) and (972, 48, 928, 1012)). dom0 reads the framebuffer size with `Hc::DomSetFocus` op `FOCUS_FB_INFO = 7`.

## Batch 23: scanout size and pane geometry (cards 23.0-23.3)
- Batch 23 adds no viewport/blit change. A guest whose virtio-gpu scanout equals its viewport (`Hc::DomGpuMode = 40`, e.g. 600x700 in (20, 48, 600, 700)) is blitted 1:1 with no scaling. Pane rects now come from `desktop_pane_rects(fb_w, fb_h)` (1280x800 unchanged; 1920x1080 gives (20, 48, 928, 1012) and (972, 48, 928, 1012)), with the size read through `FOCUS_FB_INFO = 7`. Only the calculator is tested at 1080p. See docs/DISPLAY_HIDPI.md.
