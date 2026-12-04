# Batch 17 reference — Live Host Input, Pointer Routing & Interactive Desktop

## Frozen markers
Every gate checks for fixed marker strings printed to ttyS0 by the guest or `dom0` shell:
  HVOS_INPUT_PTR_OK       (17.0) printed after `virtio-input` exposes `EV_ABS` (`ABS_X`, `ABS_Y`) + `EV_KEY` (`BTN_LEFT`) + `VIRTIO_INPUT_CFG_ABS_INFO`, routes viewport-translated pointer clicks to the focused domain, and passes Linux `evdev` verification
  HVOS_HOST_HID_OK        (17.1) printed after `dom0` / kernel host PS/2 (`i8042` IRQ 1 / IRQ 12) driver translates real host scancodes and mouse packets into `virtio_input_event` packets delivered to `focused_dom_id` (and intercepts `Alt+Tab` / `F1`–`F2` to cycle focus)
  HVOS_DESKTOP_BAR_OK     (17.2) printed after `dom0` renders the top compositor status bar (`y = 0..36` on the host Limine framebuffer) showing active domain IDs, trust border badges, and focused window indicator without overlapping tiled viewports (`y >= 44`)
  HVOS_DESKTOP_LIVE_OK    (17.3) printed after `vm-desktop` launches two interactive graphical microVMs (`app-gfx.img` + `app-gfx-alt.img`) under the live status bar, verifies pointer click + keyboard forwarding across focus switches, and tears down cleanly

## Architecture notes
- **VirtIO Pointer & Absolute Tablet Axes (17.0):** Extends `crates/virtio-modern/src/input.rs` with `EV_ABS` (`ABS_X = 0x00`, `ABS_Y = 0x01`, range `0..=32767`), `VIRTIO_INPUT_CFG_ABS_INFO`, and `BTN_LEFT = 0x110` in `EV_KEY` bitmap. Host screen coordinates `(sx, sy)` inside a domain's `ScanoutViewport (x, y, w, h)` translate cleanly into normalized `0..=32767` guest tablet coordinates (or drop if outside the viewport).
- **Host i8042 PS/2 Keyboard & Mouse Bridge (17.1):** Polls/handles host PS/2 controller (`0x60`/`0x64`) Set-1 scancodes and 3-byte PS/2 mouse packets in `dom0` / hypervisor host driver. Global compositor hotkeys (`F1`/`F2` or `Alt+Tab`) switch `focused_dom_id` directly in `dom0` without leaking the hotkey to guests; all other key and pointer events forward via `Hc::DomSendInput = 35` to the focused domain's `virtio-input` `eventq`.
- **Compositor Top Status Bar (17.2):** `dom0` draws a 36px top bar (`y = 0..36`, `1280x36` BGRX) on the Limine framebuffer using an embedded 8x16 bitmap font, displaying `HVOS DESKTOP`, `[F1] d2: left`, `[F2] d3: right`, and highlighting the currently focused domain badge.
- **Interactive Desktop Mode (`vm-desktop`, 17.3):** `dom0>` command `vm-desktop` renders the status bar, boots both containerized graphical guests side-by-side (`y = 48..768`), exercises programmatic/host-bridge key + pointer injection across focus changes, and exits cleanly with zero leaked frames.
