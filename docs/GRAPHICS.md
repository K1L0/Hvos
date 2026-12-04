# Batch 15 reference - Native 2D Graphics & Input (`virtio-gpu` + `virtio-input`)

Sources: `crates/virtio-modern/src/{lib,gpu,gpu2d,input,mmio}.rs`, `crates/kernel/src/{fb,virtio,pci,sched}.rs`, `xtask/src/iso.rs` (guest helpers), `crates/dom0-rt/src/shell.rs` (`vm-gfx`). Cards 15.0-15.4.

## Frozen markers (printed by guest userland on ttyS0; gates grep these, never dmesg)
- `HVOS_GPU_PROBE_OK` (15.0): real-guest `/init` sees a virtio device of type 0x0010 bound to a driver and `/dev/dri/card0` present (the Linux virtio-gpu driver probed the modern device).
- `HVOS_GPU_SCANOUT_OK` (15.1): `/bin/fb-fill` painted `/dev/fb0` and exited 0; the hypervisor logs `[virtio-gpu] scanout flush: flushes=.. px=.. nonzero=.. checksum=0x..` when the first non-zero pixels are blitted.
- `HVOS_INPUT_OK` (15.2): `/bin/input-read` received the synthetic Enter sequence from the virtio-input device.
- `HVOS_GFX_DEMO_OK` (15.3): `/app/run` on `app-gfx.img` (run by `vm-gfx`) painted 24 frames to `/dev/fb0`, panned after each, then exited.
The first three come from the real-guest `/init` (`REAL_INIT`), so `vm-linux-real` exercises them without extra commands.

## Devices (present in every domain; Linux only sees them in `DomLoadLinux` guests)
- virtio-gpu: slot 4 (`00:04.0`), `1af4:1050` (non-transitional, virtio type 16), class `0x038000`, subsystem `1af4:1100`, GSI 13.
- virtio-input: slot 5 (`00:05.0`), `1af4:1052` (virtio type 18), class `0x098000`, subsystem `1af4:1100`, GSI 14.
- Both are modern VirtIO 1.0 devices from the pure, host-tested `crates/virtio-modern` crate; transport layout is in docs/VIRTIO.md section 7.

## 2D scanout -> host Limine framebuffer (15.0-15.1)
- `GET_DISPLAY_INFO` reports one scanout, 1280x800. Implemented commands (`gpu2d.rs`): `RESOURCE_CREATE_2D` 0x101 (`B8G8R8A8`/`B8G8R8X8`), `RESOURCE_UNREF` 0x102, `SET_SCANOUT` 0x103, `RESOURCE_FLUSH` 0x104, `TRANSFER_TO_HOST_2D` 0x105, `RESOURCE_ATTACH_BACKING` 0x106, `RESOURCE_DETACH_BACKING` 0x107. Anything else answers `VIRTIO_GPU_RESP_ERR_UNSPEC`; cursorq commands complete with no reply.
- Limits: 32 resources, 8192 backing entries per attach, 4096 max width/height.
- No host frames are allocated for resources. Backing is a heap list of guest RAM (GPA, len) entries (multi-extent via `GuestRam`), dropped on UNREF/DETACH/device reset/`DomDestroy`. `TRANSFER_TO_HOST_2D` only validates and counts; `RESOURCE_FLUSH` reads the backing directly and blits the clamped rectangle.
- Host framebuffer: `crates/kernel/src/fb.rs::with_host_fb` takes the first Limine framebuffer (`FramebufferRequest` in `boot.rs`, accessed through the HHDM; the address is whatever Limine reports) if it is 32 bpp. With no usable framebuffer, flushes are still counted and checksummed. Stats kept: flush count, blit bytes, non-zero pixels, checksum. dom0 has no command to read the framebuffer; verify through the log line above.
- Guest kernel needs `CONFIG_DRM_VIRTIO_GPU` with `CONFIG_DRM_VIRTIO_GPU_KMS`, `CONFIG_SHMEM` and `CONFIG_FB` (without KMS the driver logs "KMS disabled" and never queries the display). `/bin/fb-fill` is a static C helper built by `build-linux-guest`.

## virtio-input (15.2)
- Queues: 0 eventq, 1 statusq. Config space: `ID_NAME`, `ID_DEVIDS` (`BUS_VIRTUAL`), event bits for `EV_KEY` (ENTER, ESC, SPACE) and `EV_LED` (CAPSL, an hvos extension). Events are standard `struct virtio_input_event` (`type`, `code`, `value`).
- Trigger: Linux drops events when no evdev client is open, so injection is guest-driven. `/bin/input-read` opens the event device and writes an `EV_LED` event; it arrives on statusq and makes the hypervisor queue the key-press / SYN / release / SYN sequence once per device reset. The sequence is delivered into eventq buffers as soon as the driver has armed them (held back while none are available).
- The 15.3 demo reads the same device and counts `EV_KEY` presses.

## `vm-gfx` and `app-gfx.img` (15.3)
- `vm-gfx` (dom0 shell, no arguments) is `run_app_guest` shared with `vm-app` (docs/MICROVM_APP.md): `DomCreate` 16384 pages, `DomLoadLinux` with `hvos.app=/app/run` and disk `app-gfx.img`, `DomUnpause` slices until Dying, `DomDestroy`, then `gfx guest exited cleanly`. `mem` free frames are identical before and after.
- `app-gfx.img` is a 128 KiB ext2 image built by `build-linux-guest` (only this image is rebuilt when the other artifacts exist). `/app/run` is a freestanding no-libc static binary (~9 KiB, raw syscalls, `gcc -nostdlib`); a glibc-static app disk (740 KiB) ran the 8 MiB kernel heap out of memory during `DomLoadLinux`. It paints `GFX_FRAMES` = 24 gradient/bar frames to `/dev/fb0`, calls `FBIOPAN_DISPLAY` after each (one flush per frame), counts key presses, prints `gfx: 24 frames <w>x<h>, <n> key presses` and `HVOS_GFX_DEMO_OK`, then exits so `/init` powers off.
- Pixels are visible only with a QEMU SDL/GTK window; CI (`-display none`) verifies by markers and the flush log line.
