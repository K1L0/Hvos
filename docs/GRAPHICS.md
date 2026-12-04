# Batch 15 reference — Native 2D Graphics & Input (`virtio-gpu` + `virtio-input`)

## Frozen markers
Every gate checks for fixed marker strings printed to ttyS0 by the guest or dom0 shell:
  HVOS_GPU_PROBE_OK   (15.0) printed after Linux PCI probes modern virtio-gpu (`1af4:1050`) and initializes controlq
  HVOS_GPU_SCANOUT_OK (15.1) printed after guest creates a 2D scanout resource, attaches backing pages, flushes a test frame, and dom0 blits non-zero pixels to the host Limine framebuffer (`0xfd000000`)
  HVOS_INPUT_OK       (15.2) printed after Linux `virtio-input` (`1af4:1052`) receives a synthetic key event from dom0 and delivers it via `/dev/input/event0`
  HVOS_GFX_DEMO_OK    (15.3) printed by `vm-gfx` after rendering an interactive/animated graphical frame to `/dev/fb0` (or `/dev/dri/card0`) and exiting cleanly

## Architecture notes
- **Modern VirtIO 1.0 PCI Transport (15.0):** `virtio-gpu` (`0x1050`) is a VirtIO 1.0+ non-transitional device. It exposes PCI Capabilities (`VIRTIO_PCI_CAP_COMMON_CFG`, `NOTIFY_CFG`, `ISR_CFG`, `DEVICE_CFG`) backed by a 64-bit MMIO BAR4 region intercepted via guest NPT `#NPF` faults (same MMIO dispatch path used by vLAPIC/IOAPIC).
- **2D Scanout -> Host Limine Framebuffer (15.1):** Supports `VIRTIO_GPU_CMD_GET_DISPLAY_INFO`, `RESOURCE_CREATE_2D` (`B8G8R8X8_UNORM`), `RESOURCE_ATTACH_BACKING` (multi-extent `GuestRam`), `SET_SCANOUT`, `TRANSFER_TO_HOST_2D`, and `RESOURCE_FLUSH`. On `RESOURCE_FLUSH`, the hypervisor blits the dirty rectangle directly into the host Limine framebuffer (`0xfd000000`, `1280x800x32` BGRX) and exposes `fb-checksum` in `dom0` shell for deterministic verification without needing a GUI window in CI.
- **virtio-input (15.2):** Exposes a `virtio-input` keyboard/pointer device (`1af4:1052`) delivering standard `struct virtio_input_event` (`type`, `code`, `value`) packets over eventq so graphical payloads receive keyboard/mouse input when launched in a QEMU SDL/GTK window.

## Batch 16 additions
- `ScanoutViewport { x, y, w, h, border_argb, visible }` lives in pure `crates/virtio-modern/src/gpu2d.rs` (`blit_tiled`); `fb.rs` is unchanged. Each domain owns its virtio-gpu, so `RESOURCE_FLUSH` nearest-neighbour scales the guest scanout into its viewport on the shared Limine fb and draws a 4 px border outside the rect. Default viewport is 0,0,1280,800 (unscaled, no border). Flushes run synchronously in the #NPF on the single CPU, so the fb is never touched concurrently.
- `Hc::DomSetViewport = 33` sets it (`VIEWPORT_QUERY` flag reads back the non-zero pixels flushed instead). `HVOS_COMP_VIEWPORT_OK` marks 16.0.
- `app-gfx-alt.img` (16.3): second freestanding static `/app/run` (checkerboard + plasma) used for the right pane of `vm-app-gui`, embedded in dom0-rt next to `app-gfx.img`. Batch 16 markers and commands: docs/COMPOSITOR.md.
