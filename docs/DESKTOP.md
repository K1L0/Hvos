# Batch 17 reference — Live Host Input, Pointer Routing & Interactive Desktop

## Frozen markers
Every gate checks for fixed marker strings printed to ttyS0 by the guest or `dom0` shell:
  HVOS_INPUT_PTR_OK       (17.0) printed after `virtio-input` exposes `EV_ABS` (`ABS_X`, `ABS_Y`) + `EV_KEY` (`BTN_LEFT`) + `VIRTIO_INPUT_CFG_ABS_INFO`, routes viewport-translated pointer clicks to the focused domain, and passes Linux `evdev` verification
  HVOS_HOST_HID_OK        (17.1) printed after the `dom0` host HID bridge (`vm-hid-test`; polls the host `i8042` output buffer, no IRQ) translates real host scancodes and mouse packets into `virtio_input_event` packets delivered to `focused_dom_id` (and intercepts `Alt+Tab` / `F1`–`F2` for focus changes)
  HVOS_DESKTOP_BAR_OK     (17.2) printed after `dom0` renders the top compositor status bar (`y = 0..36` on the host Limine framebuffer; `win-bar`) showing per-pane domain badges and the focused window without touching rows `y >= 44`
  HVOS_DESKTOP_LIVE_OK    (17.3) printed after `vm-desktop` launches two interactive graphical microVMs (`app-gfx.img` + `app-gfx-alt.img`) under the live status bar, verifies pointer click + keyboard forwarding across focus switches, and tears down cleanly

## Architecture notes (Batch 17)
- **Pointer axes (17.0):** virtio-input (`crates/virtio-modern/src/input.rs`) advertises `EV_ABS` `ABS_X = 0` / `ABS_Y = 1` (`CFG_ABS_INFO` range `0..=32767`) and `BTN_LEFT = 0x110` in `EV_KEY`. `screen_to_viewport_abs(sx, sy, (x, y, w, h))` maps host screen pixels inside a viewport to `0..=32767` (first pixel 0, last 32767) and returns `None` outside. dom0 shares the file via `#[path]`. Details: docs/VIRTIO.md.
- **Input hypercall (17.0/17.1):** `Hc::DomSendInput = 35` ops pointer move 0 / press 1 / release 2 and key press 3 / release 4, delivered only to the focused domain (docs/ABI.md).
- **Host PS/2 bridge (17.1):** dom0 pulls host i8042 bytes one at a time with `Hc::DomSetFocus` op `FOCUS_POLL_HID = 3` (`byte | 1<<8` = mouse byte, `NoEnt` = empty; the aux port is enabled on the first poll). Pure decoders in `input.rs`: `Set1Decoder` (Set-1 scancodes, `0xE0` extended), `MouseDecoder` (3-byte packets) and `Cursor` (host cursor clamped to 1280x800). `Hotkeys` consumes `F1` (window 0), `F2` (window 1) and `Alt+Tab` (cycle) together with their releases, so guests never see them; every other key is forwarded as a key op. `HidBridge` (`shell.rs`) does the routing: on a left press inside an unfocused window's viewport it focuses that window first (click-to-focus), then sends press/release with viewport-relative `ABS_X/ABS_Y`; clicks outside any window are dropped. Limit: the virtio-input device only advertises ENTER/ESC/SPACE keys (plus `BTN_LEFT`/ABS), so other forwarded keys are ignored by guest Linux.
- **Status bar (17.2):** `win-bar` / `Hc::DomSetFocus` op `FOCUS_DRAW_BAR = 4` renders a `BAR_H = 36` px bar (rows `0..36`; `BAR_GUARD_Y = 44` is the first row tiled viewports may use) with an 8x16 bitmap font: `HVOS DESKTOP` plus badges `[F1] dN: left` / `[F2] dN: right` with a trust-colour swatch; the focused badge is outlined and brighter. `FOCUS_FB_SUM = 5` (checksum of rows `rdi..height`) lets dom0 prove rows below the bar stay untouched.
- **`vm-desktop` (17.3):** draws the bar, boots `app-gfx.img` (left, (20, 48, 600, 700), blue `0x0022AAFF`) and `app-gfx-alt.img` (right, (660, 48, 600, 700), emerald `0x0000A86B`) side by side, runs a scripted `F1` / `F2` / click sequence through `HidBridge` with badge and border repaint on each focus change, pumps live host i8042 input each slice, then clears focus and destroys both domains (`mem` free frames identical before/after). Prints `HVOS_DESKTOP_LIVE_OK`.
- **Regression (17.4):** `scripts/gate-17.4.sh` checks that DESKTOP/COMPOSITOR/VIRTIO/ABI/DOM0 mention Batch 17 and runs p160, p163, p170-p173 three at a time against one ISO.

## Batch 18: full keyboard, cursor sprite, persistent desktop (cards 18.0-18.3)
- The Batch 17 limit (only ENTER/ESC/SPACE reach guests) is lifted: virtio-input advertises Linux `KEY_*` `1..=127` plus `BTN_LEFT`/`BTN_RIGHT`, and `Set1Decoder` covers the full US-QWERTY Set-1 + `0xE0` extended set. `vm-keymap-test` proves it.
- `Ctrl+Alt+Q` joins `F1`/`F2`/`Alt+Tab` in `Hotkeys` as the exit chord (consumed, never forwarded).
- Host cursor sprite: `CursorOverlay` + `FOCUS_DRAW_CURSOR = 6` (`win-cursor-test`). `vm-desktop-live [--ticks N | --self-test]` is the persistent desktop; see docs/LIVE_DESKTOP.md.
- `scripts/gate-18.4.sh` runs the Batch 17-18 regressions (p170, p173, p180-p183) three at a time.

## Batch 19: terminal desktop (cards 19.0-19.3)
- `vm-term-desktop [--self-test]` is the `vm-desktop` layout (bar, left (20, 48, 600, 700) blue, right (660, 48, 600, 700) emerald) with two framebuffer-terminal guests booted from the ext4 `virtio-blk` rootfs `term-rootfs.img` (`switch_root`, `/bin/hvos-fbterm` + PTY `/bin/sh -i`) rather than `app-gfx.img`. Keyboard goes through the Batch 18 full key matrix. Details: docs/GUI_TERM.md, docs/LIVE_DESKTOP.md.
- `scripts/gate-19.4.sh` runs the Batch 18-19 regressions (p180, p183, p190-p193) three at a time.
