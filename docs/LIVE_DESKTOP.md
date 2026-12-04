# Batch 18 reference — Full Keyboard Matrix, Cursor Sprite & Live Interactive Desktop

## Frozen markers
Every gate checks for fixed marker strings printed to ttyS0 by the guest or `dom0` shell:
  HVOS_KEYMAP_FULL_OK     (18.0) printed after `virtio-input` exposes the full US-QWERTY + modifiers + navigation/arrow `EV_KEY` bitmap (`KEY_ESC`..`KEY_DELETE`) and delivers arbitrary alphanumeric/modifier keys into Linux `evdev`
  HVOS_CURSOR_SPRITE_OK   (18.1) printed after the compositor renders a non-destructive 12x19 ARGB arrow cursor sprite on `0xfd000000` with save/restore under-cursor backing pixels so moving the cursor leaves zero trails across viewports or status bar
  HVOS_DESKTOP_LOOP_OK    (18.2) printed after `vm-desktop-live` runs a persistent interactive compositor loop (re-launching/looping guest frames until `Ctrl+Alt+Q` / `Esc` exit chord or `--max-ticks` budget) while servicing live `FOCUS_POLL_HID` keyboard/mouse events and cursor movement
  HVOS_DESKTOP_E2E_OK     (18.3) printed after an end-to-end interactive desktop session verifies typing QWERTY text (`"hvos"`), `Alt+Tab` focus cycling, click-to-focus with visible cursor movement, and clean exit with zero leaked frames

## Architecture notes
- **Full US-QWERTY `EV_KEY` Matrix (18.0):** Expands `crates/virtio-modern/src/input.rs` `EV_KEY` capability bitmap from `{ENTER, ESC, SPACE, BTN_LEFT}` to full Linux `KEY_*` codes (`1..=127`: letters `A-Z`, digits `0-9`, punctuation, `Shift`/`Ctrl`/`Alt`, `Tab`, `Backspace`, `Enter`, `Space`, arrows, `Home`/`End`/`PgUp`/`PgDn`/`Delete`, plus `BTN_LEFT`/`BTN_RIGHT`) and completes Set-1 PS/2 scancode + `0xE0` extended translation.
- **Compositor Cursor Overlay (18.1):** Adds `CursorOverlay` in `crates/virtio-modern/src/gpu2d.rs` (invoked via `Hc::DomSetFocus` op `FOCUS_DRAW_CURSOR = 6`) that restores previously saved under-cursor framebuffer pixels, saves the new `12x19` patch at `(cx, cy)`, and draws a white-bordered black pointer arrow without corrupting underlying guest scanouts or the `y = 0..36` status bar.
- **Persistent Interactive Desktop Loop (`vm-desktop-live`, 18.2–18.3):** `dom0>` command `vm-desktop-live [--ticks N]` enters a continuous compositor loop polling `FOCUS_POLL_HID` on every scheduler slice, updating cursor sprite coordinates on mouse movement, routing full QWERTY keystrokes and clicks to the active pane, and exiting cleanly on `Ctrl+Alt+Q` (or when `--ticks N` finishes in automated gates).
