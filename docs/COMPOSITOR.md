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
- **Containerized Side-by-Side GUI Launcher (`vm-app-gui`, 16.3):** `dom0>` command `vm-app-gui` boots two isolated Linux microVMs concurrently with distinct trust border colors (`0x0022AAFF` blue, `0x00FF8800` amber), composites both windows side-by-side on the host framebuffer, tests focus switching, and destroys both domains cleanly on exit.
