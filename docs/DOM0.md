# Batch 5 reference: ELF64 loader, domain hypercalls, and `dom0-rt`
Goal: promote the control plane out of ring-0 hypervisor code into a privileged `dom0-rt` guest loaded as a Limine module.

## Build modes
- Default build: unchanged. Boots, runs Phase 1 to 3, exits QEMU. All Batch 0 to 4 gates stay green.
- `--features shell`: unchanged from Batch 4 (in-hypervisor serial shell).
- `--features selftest-cpl` (card 5.1): runs a ring-3 user-mode guest payload that executes `VMMCALL` and verifies `#GP(0)` injection.
- `--features dom0` (card 5.4): after Phase 3 completes, loads `boot/dom0.elf` from the Limine module list into Domain 1 (`dom0`, privileged) and runs the scheduler until `dom0` issues `Hc::Shutdown`.

## Privilege model
- Domain 1 when booted under `--features dom0` is `dom0` (`privileged = true`).
- Unprivileged domains (`privileged = false`, such as `domU` guests spawned by `dom0`) receive `Errno::Perm` (-1) on `DomCreate`, `DomBuild`, `DomUnpause`, `DomPause`, `DomDestroy`, `DomList`, and `Shutdown`.
- Both `dom0` and `domU` may call `Version`, `ConsoleWrite`, `ConsoleRead`, `SchedYield`, and `SysInfo`.
- Any `VMMCALL` executed with guest `CPL != 0` injects `#GP(0)` (`event_inj(13, EVT_EXCEPTION, Some(0))`) without advancing `RIP`.

## `dom0-rt` memory map & Limine module
- `xtask iso` builds `crates/dom0-rt` (`x86_64-unknown-none`, release) and copies the resulting ELF binary to `iso_root/boot/dom0.elf` alongside a `module_path: boot():/boot/dom0.elf` entry in `limine.conf`.
- `dom0` is allocated 32 MiB (8192 contiguous host frames, GPA `0..0x0200_0000`, `crates/kernel/src/hv.rs`; 2 MiB before card 12.0) so it has room for its ELF segments (`0x0001_0000`+, including ~4 MiB of embedded guest images in `.rodata`), the stack (top `0x01FF_0000`), and the staging buffers at `0x0180_0000..` (above the embedded images, below the stack) for child guest images and hypercall request structs: `0x0180_0000` SysInfo, `0x0180_1000` DomCreate, `0x0180_1100` DomBuild, `0x0180_2000` DomList, `0x0180_3000` console read buffer, `0x0180_4000` GrantMap request, `0x0180_5000` LinuxLoadReq. Foreign grant pages are mapped just above dom0 RAM at `FOREIGN_GPA = 0x0200_0000` (was `0x0020_0000`, which now lies inside RAM).
- `dom0` sets up its own 4-level page tables identity-mapping `0..1 GiB` (2 MiB pages) before paging or runs with paging enabled using its mapped RAM.

## Exact log strings required by Batch 5 gates
- Card 5.1 (`--features selftest-cpl`):
  - `[svm] guest exception vec=13` (or `[sched] d1 died: exception vec=13`)
  - `[hvos] cpl selftest ok`
- Card 5.3 / 5.4 (`--features dom0`):
  - `[hvos] dom0 module found (`
  - `[hc] (d1) [dom0] online abi=1 hv=1`
  - `[hc] (d1) [dom0] sysinfo cpus=`
  - `[hc] (d1) [dom0] spawned dom2`
  - `[hc] (d2) hello tick 0`
  - `[hc] (d2) hello tick 2`
  - `[hc] (d1) [dom0] destroyed dom2`
  - `[hvos] dom0 shutdown`

## Log hygiene
- New log lines must never contain `"UNHANDLED"`, `"KERNEL PANIC"`, or `"[exc] #"`.
- Default build and `--features shell` behavior must not change.

## Try it
Needs /dev/kvm and qemu-system-x86_64. Build the kernel with dom0 enabled, bundle the ISO, then boot under KVM:

    cargo build -p hvos-kernel --target x86_64-unknown-none --release --features dom0
    cargo xtask iso
    qemu-system-x86_64 -M q35 -accel kvm -cpu host -smp 1 -m 512M -cdrom target/hvos.iso \
        -serial stdio -display none -no-reboot -device isa-debug-exit,iobase=0xf4,iosize=0x04

Or let xtask drive QEMU and check the log:

    cargo xtask test-qemu --image target/hvos.iso --name dom0 --kvm --timeout 150 --expect "[hvos] dom0 shutdown"

Expected serial output ends with `[hc] (d1) [dom0] destroyed dom2` and `[hvos] dom0 shutdown`.
Rebuild without `--features dom0` and re-run `cargo xtask iso` to restore the default ISO.

## Batch 6: LAPIC timer preemption & `dom0>` interactive shell
- **Preemption (`6.0`–`6.1`):**
  - Host xAPIC MMIO base (`0xFEE0_0000` mapped via HHDM) configures LVT Timer at vector `0x20` (32, above CPU exceptions `0..31`) in periodic mode, with IDT vector `0x20` acknowledging EOI.
  - Guest VMCBs enable `W3_INTR` (`1 << 0` in `OFF_INTERCEPT_W3`) with `INT_CTL_V_INTR_MASKING` so physical timer interrupts cause `EXIT_INTR` (`0x60`) without injecting into the guest, allowing `sched.rs` to preempt CPU-bound guests.
  - Under `--features selftest-preempt` (card `6.1`), a spinning `jmp $` guest (`dom2`) is preempted while `dom1` (`hello`) completes its 3 ticks and prints `"[hvos] preempt selftest ok"`.
- **Interactive `dom0>` shell (`6.2`–`6.4`):**
  - `crates/dom0-rt` links `hvsh` (`no_std`) and implements `hvsh::Backend` over `Hc::SysInfo`, `Hc::DomCreate`, `Hc::DomBuild`, `Hc::DomUnpause`, `Hc::DomPause`, `Hc::DomDestroy`, `Hc::DomList`, and `Hc::Shutdown`, reading input via `Hc::ConsoleRead` and printing via `Hc::ConsoleWrite`.
  - Building `dom0-rt` with `--features shell` (and `hvos-kernel` with `--features dom0` or `cargo xtask dom0-shell`) boots into the `dom0> ` prompt instead of the automated `5.3` demo script.
  - Supported `dom0>` commands: `help`, `echo`, `sys-info`, `mem`, `vm-create <hello|npf|spin> [name]`, `vm-list`, `vm-run [id]`, `vm-kill <id>`, `quit`.
- **Exact log strings required by Batch 6 gates:**
  - Card `6.0` (`--features selftest-lapic`): `"[lapic] timer armed vec=0x20"` and `"[hvos] lapic selftest ok"`.
  - Card `6.1` (`--features selftest-preempt`): `"[hc] (d1) hello tick 2"` and `"[hvos] preempt selftest ok"`.
  - Card `6.3` / `6.4` (`dom0-shell`): `"dom0> "` prompt, `"bye"` on `quit`, and zero frame drift on `mem` after `vm-kill`.

## `vm-linux-live` (card 13.4, human-verified only)
Boots the same real Linux guest as `vm-linux-real` but forwards host keystrokes to COM1 (`Hc::DomConsoleInput`) and shows guest ttyS0 output as the hypervisor flushes it (line-buffered, so text appears after a newline). `Ctrl-]` (0x1D) detaches to `dom0> ` and leaves the guest alive (`vm-kill <id>`); if the guest powers off, the domain is destroyed. No automated gate can type at it; see docs/LINUX_IRQ_VIRTIO.md "Card 13.4 scope note".

## Try it (`dom0-shell`)
Needs /dev/kvm and qemu-system-x86_64. Build dom0-rt with the shell, stage the ISO and boot it interactively:

    cargo xtask dom0-shell

(`--dry-run` prints the steps only; `--no-kvm` skips KVM.) Example session at the `dom0> ` prompt:

    dom0> sys-info
    dom0> mem
    dom0> vm-create hello w1
    dom0> vm-run 2
    dom0> vm-create spin s1
    dom0> vm-run 3
    dom0> vm-kill 2
    dom0> vm-kill 3
    dom0> mem
    dom0> quit
    bye

`vm-run` on `spin` returns after its preemption budget (timer-preempted) instead of hanging. `mem` reports the same free-frame count before `vm-create` and after `vm-kill`.

## Batch 14: `vm-app` and `vm-linux-live` fix
- `vm-app` (card 14.4, `shell.rs::vm_app`, no arguments): `DomCreate` (16384 pages, name `app`), `DomLoadLinux` with the real bzImage/initramfs, a command line ending in `hvos.app=/app/run` and `app-hello.img` as disk, then `DomUnpause` slices until the domain is Dying, then `DomDestroy`. No console script is typed. Guest output (`[linux-ttyS0] (d<id>) HVOS_APP_OK`) appears on the console. If the artifacts are empty it prints a hint to run `cargo xtask build-linux-guest` and rebuild the ISO.
- Leak-free lifecycle: guest RAM and the disk frames (`Domain.allocs`) are freed by `DomDestroy`, so `mem` free frames after `vm-app` equal the count before it (gate-14.4 checks this).
- `vm-linux-live` `ConsoleRead` cap (fixed in 13.4, `shell.rs`): each read requests `min(LIVE_PENDING - npend, CHUNK)` bytes, so it never overflows the 64-byte hold buffer. The old condition `npend + CHUNK <= LIVE_PENDING` was never true, so nothing was read.
- Since 14.0 `vm-linux-live` echoes typed characters immediately (byte-immediate UART) and `poweroff -f` no longer triggers the vector 36 storm; the quirks listed above are fixed.

## Batch 15: `vm-gfx` and embedded images
- `vm-gfx` (card 15.3, `shell.rs::vm_gfx`, no arguments): `run_app_guest`, shared with `vm-app`. `DomCreate` 16384 pages (name `gfx`), `DomLoadLinux` with the real bzImage/initramfs, `hvos.app=/app/run` and `app-gfx.img` as disk, `DomUnpause` slices until Dying, `DomDestroy`, then `gfx guest exited cleanly`. Guest output (`HVOS_GFX_DEMO_OK`) appears as `[linux-ttyS0] (d<id>) ...`. Empty artifacts print a hint to run `cargo xtask build-linux-guest` and rebuild the ISO. `mem` free frames are identical before and after.
- dom0-rt also embeds `target/linux-guest/app-gfx.img` (`LINUX_DISK_GFX`) next to `app-hello.img`; the staging buffers at `0x0180_0000..` still sit above the embedded images. The bigger initramfs (static `fb-fill` / `input-read`, ~4.35 MB) is why the `DomLoadLinux` initrd cap is 8 MiB (docs/LINUX_GUEST.md section 9).
- `vm-linux-real` and `vm-app` need no new commands for the GPU/input markers: the guest `/init` prints them (docs/GRAPHICS.md). dom0 has no framebuffer-read command; check the `[virtio-gpu] scanout flush:` log line.
- `scripts/gate-15.4.sh` runs the Batch 14-15 regressions (14.2, 14.3, 14.4, 15.1, 15.2, 15.3) three at a time against one ISO.

## Batch 16 commands (compositor)
- `win-layout tile|full` (16.0): one-shot; `tile` makes the next `vm-gfx` guest use `Hc::DomSetViewport` (40, 60, 580, 680, blue border) after `DomCreate`.
- `win-focus <dom_id|none>` (16.2): `Hc::DomSetFocus` `FOCUS_SET`.
- `vm-gfx-dual` (16.1): two `gfx` guests side by side, left blue / right amber, interleaved with `DomUnpause`, flushed pixels checked via `VIEWPORT_QUERY`; prints `HVOS_COMP_MULTI_OK`.
- `vm-focus-test` (16.2): key events injected via `FOCUS_INJECT` reach only the focused guest; prints `HVOS_COMP_FOCUS_OK`.
- `vm-app-gui` (16.3): `app-gfx.img` left (blue `0x0022AAFF`) and `app-gfx-alt.img` right (emerald `0x0000A86B`), focus-highlighted borders, both destroyed on exit, `mem` free frames identical; prints `HVOS_COMP_APP_GUI_OK`. dom0-rt embeds `app-gfx-alt.img` next to `app-gfx.img`.
- `scripts/gate-16.4.sh` runs the Batch 15-16 regressions (p151, p153, p160-p163) three at a time against one ISO.

## Batch 17 commands (host input and desktop)
- `vm-ptr-test` (17.0): boots a tiled graphical guest, clicks the centre of its viewport via `Hc::DomSendInput = 35` (`screen_to_viewport_abs`; a click outside the viewport must not translate); the guest logs `EV_ABS` + `BTN_LEFT`. Prints `HVOS_INPUT_PTR_OK`.
- `vm-hid-test` (17.1): boots domA/domB, feeds simulated Set-1 scancodes and a 3-byte mouse click through `HidBridge` (`F1`, `F2`, `Alt+Tab` are consumed; a click auto-focuses the window under the cursor); per-domain event counts checked. Prints `HVOS_HOST_HID_OK`.
- `win-bar` (17.2): `FOCUS_DRAW_BAR = 4`; checks pixels landed in rows 0..36 and rows >= 44 are unchanged (`FOCUS_FB_SUM = 5`). Prints `HVOS_DESKTOP_BAR_OK`.
- `vm-desktop` (17.3): interactive side-by-side session (blue left, emerald right) under the bar; live host i8042 polling (`FOCUS_POLL_HID = 3`) plus scripted `F1`/`F2`/click; focus cleared and both domains destroyed on exit, `mem` free frames identical. Prints `HVOS_DESKTOP_LIVE_OK`.
- `scripts/gate-17.4.sh` runs the Batch 16-17 regressions (p160, p163, p170-p173) three at a time. Details: docs/DESKTOP.md, docs/ABI.md.

## Batch 19 commands (block-backed container rootfs)
- `vm-blk-rootfs-test` (19.0): boots the real guest with `hvos_blk_root=1` and `term-rootfs.head` (the 16 MiB ext4 `term-rootfs.img` without its zero tail, `LinuxLoadReq.disk_cap_mib = 16`) as `/dev/vda`. `/init` mounts it, moves /dev /proc /sys and runs `switch_root`; the block rootfs `/sbin/init` verifies `/dev/vda` is `/`, `/etc/hvos-term-release` and `/bin/sh` and powers off. dom0 prints `HVOS_BLK_ROOTFS_OK` after that power-off and a clean `DomDestroy`; `mem` free frames (including the 16 MiB disk) are identical before and after. Build: `cargo xtask build-linux-guest` (writes `target/linux-guest/term-rootfs.img` + `.head`, deterministic), then rebuild the ISO. Gate: `scripts/gate-19.0.sh`.

## Batch 18 commands (keyboard, cursor, live desktop)
- `vm-keymap-test` (18.0): injects a range of QWERTY/modifier keys via `DomSendInput` key ops; the guest logs the keycodes it receives. Prints `HVOS_KEYMAP_FULL_OK`.
- `win-cursor-test` (18.1): moves the cursor sprite (`FOCUS_DRAW_CURSOR = 6`) and checks that restore leaves no trail and the bar is intact. Prints `HVOS_CURSOR_SPRITE_OK`.
- `vm-desktop-live [--ticks N | --self-test]` (18.2-18.3): persistent desktop (bar, cursor, two panes re-spawned if they exit, live host keyboard/mouse) until `Ctrl+Alt+Q`, or `N` loop iterations; `--self-test` runs the scripted end-to-end session. Prints `HVOS_DESKTOP_LOOP_OK` / `HVOS_DESKTOP_E2E_OK`; `mem` free frames identical before and after. Details: docs/LIVE_DESKTOP.md.
- `scripts/gate-18.4.sh` runs the Batch 17-18 regressions (p170, p173, p180-p183) three at a time.

- `vm-fbterm-render-test` (19.1): boots `term-rootfs.head` with `hvos_fbterm=1` in the tiled viewport; `/bin/hvos-fbterm --render-only` draws banner + prompt; dom0 requires a clean power-off and `flushed_px > 0`, destroys the domain, then prints `HVOS_FBTERM_RENDER_OK`.
- `vm-fbterm-shell-test` (19.2): `hvos_fbterm=2`; waits until `flushed_px > 0` (shell listening), types `echo HVOS_SHELL_EXEC_OK` + Enter through `DomSendInput` key ops (2 slices between keys), requires a clean guest power-off (the guest checks the output row) and more flushed pixels than before typing, destroys the domain, prints `HVOS_FBTERM_SHELL_OK`.
- `vm-term-desktop [--self-test]` (19.3): two `hvos_fbterm=2 hvos_term_free=1` terminals side by side under the bar and cursor. No arguments: live loop (respawn on shell exit, `Ctrl+Alt+Q` exits, prints `term-desktop: exited`). `--self-test`: scripted session, prints `HVOS_TERM_DESKTOP_OK`. Cursor hidden, focus cleared and both domains destroyed on every path; `mem` free frames identical.
- `scripts/gate-19.4.sh` (19.4) runs the Batch 18-19 regressions (p180, p183, p190-p193) three at a time. Details: docs/GUI_TERM.md.

## Batch 20 commands (virtio-net and inter-VM networking)
- `vm-net-probe` (20.0): raw-frame probe over `Hc::DomNetIo = 36`; prints `HVOS_NET_PROBE_OK`.
- `vm-net-ping` (20.1): DHCP lease, ARP and `ping -c 2 10.0.2.2` served by dom0's `NetGateway`; prints `HVOS_NET_DHCP_PING_OK`.
- `vm-net-http` (20.2): `wget` of `http://10.0.2.2:8080/` from the user-space TCP endpoint; prints `HVOS_NET_TCP_HTTP_OK`.
- `vm-net-desktop [--self-test]` (20.3): two networked terminal guests on the `NetSwitch` (`NetFabric` pumps frames each slice); `--self-test` prints `HVOS_NET_INTERVM_OK`. The interactive mode (no `--self-test`) is smoke-tested only, not human-verified. Each command destroys its domains; `mem` free frames are identical before and after.
- `scripts/gate-20.4.sh` runs the Batch 19-20 regressions (p190, p193, p200-p203) three at a time. Details: docs/NET.md.

## Batch 21 commands (host uplink)
- Batch 21 commands: `host-net-probe` (21.0, `HVOS_UPLINK_NIC_OK`), `vm-uplink-ping` (21.1, `HVOS_UPLINK_PING_OK`), `vm-uplink-http` (21.2, `HVOS_UPLINK_HTTP_OK`), `vm-net-desktop --uplink-test` (21.3, `HVOS_UPLINK_DESKTOP_OK`). dom0's `NetFabric::enable_uplink` reads the NIC MAC through `Hc::HostNetIo = 37`, resolves the SLIRP gateway MAC by ARP, and pumps up to 16 host frames per call. Interactive `vm-net-desktop` without flags is not verified by hand.
- `scripts/gate-21.4.sh` runs the Batch 20-21 regressions (p201, p203, p210-p213) three at a time. Details: docs/UPLINK.md.

## Batch 22 commands (writable and persistent disks)
- Batch 22 commands: `vm-blk-write-test` (22.0, `HVOS_BLK_WRITE_OK`): the real guest remounts `/dev/vda` rw, writes `/persist-marker.txt` and powers off; dom0 requires dirty sectors > 0 before `DomDestroy`. `vm-blk-persist-test` (22.1, `HVOS_BLK_PERSIST_OK`): `dom1` writes a token on persistent slot 0, is destroyed, `dom2` attaches the same slot and verifies the token, then the slot is released. `host-blk-sync-test` (22.2, `HVOS_HOST_BLK_SYNC_OK`): dirty sectors are copied through `Hc::HostBlkIo = 38` to the host `virtio-blk-pci` disk and read back. Each destroys its domains; `mem` free is unchanged.
- `vm-term-desktop [--self-test | --persist | --persist-test]` and `vm-net-desktop [--self-test | --uplink-test | --persist]` (22.3): `--persist` puts `domA` / `domB` on `PersistDisk` slots 0 / 1 so files survive pane respawns. The interactive `--persist` mode is NOT verified by hand. `vm-term-desktop --persist-test` is headless and prints `HVOS_PERSIST_DESKTOP_OK`.
- `PersistDisk` (`crates/dom0-rt/src/shell.rs`) is an RAII handle on a kernel-side disk slot (`DomSetDisk` `DISK_PERSIST` / `DISK_ATTACH` / `DISK_RELEASE`); `Drop` releases the slot. dom0 passes `u32::MAX` as the ignored target for `DISK_RELEASE`.
- `scripts/gate-22.4.sh` runs the Batch 19-22 regressions (p190, p213, p220-p223) three at a time. Details: docs/STORAGE.md.

- `desktop-layout-test` (card 23.2): checks the pure `desktop_pane_rects(fb_w, fb_h)` for 1280x800 (fixed (20, 48, 600, 700) / (660, 48, 600, 700)), 1920x1080 ((20, 48, 928, 1012) / (972, 48, 928, 1012)) and the active framebuffer (`FOCUS_FB_INFO`); prints `HVOS_DESKTOP_1080P_OK`.

## Batch 23 commands (native-aspect desktop)
- Batch 23 commands: `vm-scanout-resize-test` (23.0, `HVOS_SCANOUT_RESIZE_OK`), `vm-fbterm-hidpi-test` (23.1, `HVOS_FBTERM_HIDPI_OK`), `desktop-layout-test` (23.2, `HVOS_DESKTOP_1080P_OK`), `vm-term-desktop --hidpi-test` (23.3, `HVOS_HIDPI_DESKTOP_OK`). `vm-term-desktop` and `vm-net-desktop` take `[--font-scale 1|2]`; their live panes use `DeskLayout::native` (pane rects from `desktop_pane_rects`, scanout = pane size via `Hc::DomGpuMode`). Interactive 1:1 mode is not verified by hand.
- `scripts/gate-23.4.sh` runs the Batch 19-23 regressions (p193, p223, p230-p233) three at a time. Details: docs/DISPLAY_HIDPI.md.

## Batch 24 (card 24.0): Alpine rootfs
- `cargo xtask build-alpine-guest` writes `target/linux-guest/alpine-rootfs.img` (+ `alpine-rootfs.head`, embedded by dom0-rt); `cargo xtask iso --dom0-shell` runs it too and only warns if the tarball cannot be fetched. `vm-alpine-boot-test` boots a 192 MiB domain on the writable 64 MiB image (persistent slot 0) and prints `HVOS_ALPINE_ROOTFS_OK`. dom0's staging buffers now start at `0x0180_0000` (see docs/ABI.md).

## Batch 24 commands (Alpine rootfs, DNS, `apk`, and desktop)
- `vm-alpine-boot-test` (24.0): 192 MiB Alpine domain on writable 64 MiB `alpine-rootfs.img` (slot 0); prints `HVOS_ALPINE_ROOTFS_OK`.
- `vm-alpine-dns-test` (24.1): DHCP lease (`10.0.2.15`) + DNS query to `10.0.2.3` over SLIRP uplink; prints `HVOS_ALPINE_DNS_OK`.
- `vm-alpine-apk-test` (24.2): `apk update && apk add --allow-untrusted hvos-hello` from `10.0.2.100`, executes `/usr/bin/hvos-hello`, reboots a second domain on slot 0 to verify persistence; prints `HVOS_ALPINE_APK_OK`.
- `vm-alpine-desktop [--persist] [--font-scale 1|2] [--self-test]` (24.3): two 128 MiB Alpine panes (`10.0.2.15` slot 0, `10.0.2.16` slot 1) with `1:1` HiDPI scanouts (`600x700` on `1280x800`), `NetSwitch` + SLIRP uplink, and persistent 64 MiB `ext4` disks; `--self-test` prints `HVOS_ALPINE_DESKTOP_OK`.
- `scripts/gate-24.4.sh` runs the fast parallel Batch 23–24 regression (`p233`, `p240`–`p243`) three at a time. See `docs/USAGE.md` and `docs/ALPINE.md`.
