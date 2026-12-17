# hvOS Operator & Developer Usage Guide

This guide covers building hvOS, booting it under QEMU/KVM, running interactive or scripted `dom0>` sessions, using the graphical desktops, and referencing every `dom0>` shell command.

---

## 1. Host Prerequisites

- **Hardware / KVM**: x86_64 host with AMD-V (`SVM` + `NPT`) and read/write access to `/dev/kvm`. Plain QEMU TCG can boot the host kernel, while hypervisor/domU workloads require `--kvm`.
- **Toolchain**: Rust `nightly` with the bare-metal target:
  ```bash
  rustup target add x86_64-unknown-none
  ```
- **System tools**: `qemu-system-x86_64`, `xorriso`, `mke2fs`, `debugfs`, `openssl`, `gcc` (for freestanding guest helpers), and `curl` (to fetch `alpine-minirootfs` if not already cached).

---

## 2. Building Guest Images & the Bootable ISO

Build the upstream Linux guest artifacts (`bzImage-real`, `initramfs-real.cpio`, `term-rootfs.img`, `app-*.img`):

```bash
cargo xtask build-linux-guest          # add --force to rebuild cached images
```

`cargo xtask build-alpine-guest`: builds the deterministic **128 MiB** Alpine Linux rootfs (`target/linux-guest/alpine-rootfs.img` from cached `target/cache/alpine-minirootfs-3.21.10-x86_64.tar.gz`) with `/etc/ssl/certs/ca-certificates.crt` staged from the host.
- `cargo xtask live-gui`: passes `-rtc base=utc` (as does `test-qemu`), enabling `dom0` to read host UTC via CMOS RTC (`0x70`/`0x71`) and inject `hvos_epoch=<unix_seconds>` into every Linux guest kernel command line.

```bash
cargo xtask build-alpine-guest         # add --force to rebuild
cargo xtask build-alpine-gui           # builds target/alpine-gui/gui-rootfs.ext4 (Xorg fbdev + Openbox + PCManFM + Dillo) + the four daily-driver `.hvpkg` bundles
cargo xtask build-alpine-xfce          # builds target/alpine-xfce/xfce-rootfs.ext4 (full XFCE4 + Firefox ESR dark desktop, card 42.2)
cargo xtask build-debian-trixie        # builds target/debian-trixie/trixie-rootfs.ext4 (Debian 13 trixie minimal glibc rootfs, card 44.0; cached, --force rebuilds)
cargo xtask pack-hvpkg                 # build a deterministic HVPKG01 application bundle (see below)
```

`cargo xtask pack-hvpkg` (card 40.0) builds a deterministic `HVPKG01` bundle (104-byte `PkgHeader` + payload) on the host:

```bash
cargo xtask pack-hvpkg --name <pkg> --version <ver> --zones <work,disp,vault> \
  --format raw|tar.gz|apk [--run-hook] --input <file_or_dir> --out <out.hvpkg>
cargo xtask pack-hvpkg --verify <out.hvpkg>      # re-parse + round-trip validate
```

`--format tar.gz` deterministically archives a directory (sorted entries, zeroed mtime/uid/gid/uname/gname, `mtime=0` gzip); `--format raw`/`apk` wrap the `--input` bytes verbatim. `--zones` sets `allowed_zones_mask` (`work`/`disp`/`vault`); `--run-hook` sets `PKG_FLAG_RUN_HOOK` (run the bundle's post-install hook). `--verify` re-checks magic/version/zones/length/SHA-256.

Build the kernel, `dom0-rt`, and bootable `target/hvos.iso`:

```bash
cargo xtask iso --dom0-shell
```

`cargo xtask iso` also accepts:
- `--kernel <path>`: custom kernel ELF instead of the release build.
- `--dom0-shell`: bundle `dom0-rt` with the interactive `dom0>` shell.
- `--linux-image <bzImage>` / `--initramfs <cpio>`: stage custom guest images into `target/linux-guest/`.
- `--force-synthetic`: regenerate synthetic test payloads even if present.

---

## 3. Booting & QEMU Modes

### Interactive Graphical Desktop (`cargo xtask live-gui`)

```bash
cargo xtask live-gui [--gtk | --vnc] [--gui] [--font-scale 1|2] [--no-persist] [--no-kvm] [--build] [--dry-run]
```

Builds `target/hvos.iso` if missing (or when `--build` is passed or `target/alpine-gui/gui-rootfs.ext4` is newer than the ISO), starts the SLIRP `HttpResponder` + `target/qemu-test/livegui-persist.img`, launches QEMU (`-smp 4 -m 1536M`) with `-display gtk,gl=off` (or `-vnc :0` with `--vnc`) and `-serial mon:stdio`, and automatically injects `vm-alpine-desktop --tabs --font-scale <N>` (or `vm-alpine-desktop --gui --font-scale <N>` when `--gui` is passed).

### Interactive Serial Shell (`cargo xtask dom0-shell`)

```bash
cargo xtask dom0-shell [--dry-run] [--no-kvm]
```

Builds `hvos-kernel` (`--features dom0`), stages `target/hvos.iso` (`iso --dom0-shell`), and launches QEMU with:
- `-M q35 -m 512M -smp 1 -display none -serial mon:stdio -no-reboot`
- `-device isa-debug-exit,iobase=0xf4,iosize=0x04`
- `-accel kvm -cpu host` (unless `--no-kvm` or `/dev/kvm` is unavailable)

> **Note:** `cargo xtask dom0-shell` uses `-display none` and does **not** attach the SLIRP `virtio-net-pci` uplink NIC or the `persist0` host disk. Use `cargo xtask test-qemu` (below) for uplink, `10.0.2.100`, host-disk, or graphical runs.

Use `cargo xtask shell [--dry-run] [--no-kvm]` to boot the built-in kernel `hvsh` shell without `dom0`.

### Scripted & Full-Device Runner (`cargo xtask test-qemu`)

```bash
cargo xtask test-qemu --image target/hvos.iso --name <run> --kvm --timeout <secs> \
  [--input '<escaped-commands>'] \
  [--expect '<string>']... [--not '<string>']... \
  [--qemu-arg '<arg>']...
```

`test-qemu` writes logs to `target/qemu-test/<run>.log`, starts an ephemeral host `HttpResponder` on `127.0.0.1:0`, and attaches:
1. **SLIRP Uplink NIC (`virtio-net-pci`)**:
   `-netdev user,id=net0,guestfwd=tcp:10.0.2.100:80-tcp:127.0.0.1:<port>`
2. **Host Persistence Disk (`virtio-blk-pci`)**:
   32 MiB raw sparse image at `target/qemu-test/<run>-persist.img`.

#### Commands Requiring `test-qemu` Devices
- **SLIRP `virtio-net` uplink**: `host-net-probe`, `vm-uplink-ping`, `vm-uplink-http`, `vm-net-desktop --uplink-test`, `vm-alpine-dns-test`, `vm-alpine-apk-test`, `vm-alpine-desktop`.
- **`10.0.2.100:80` `guestfwd` HTTP/APK responder**:
  - `vm-uplink-http` and `vm-net-desktop --uplink-test` (`GET /` -> `HVOS_HOST_HTTP_OK`).
  - `vm-alpine-apk-test` (`/alpine/v3.21/main/x86_64/APKINDEX.tar.gz` and `hvos-hello-1.0.0-r0.apk`).
  - `vm-alpine-desktop --self-test` (`GET /`).
- **Host persistence disk (`persist0` or `-device nvme`)**: `host-blk-sync-test`, `host-nvme-probe`, `vm-alpine-desktop --smp-test`.

#### Scripted vs. Interactive Sessions
- **Scripted**: Pass `--input '\r\r\rmem\nsys-info\nquit\n'`. The leading `\r\r\r` prevents early bytes from being dropped before UART initialization. Supported escapes are `\r`, `\n`, and `\\`.
- **Interactive with display/PS/2**: Run `test-qemu` with `--qemu-arg -display --qemu-arg gtk` (or `sdl`) and a longer `--timeout`, or invoke `qemu-system-x86_64` directly with `target/hvos.iso` and `-serial mon:stdio`.

#### GUI Template & Host Audio Environment
- **`HVOS_GUI_TEMPLATE=xfce`** (card 42.2): every runner (`test-qemu`, `live-gui`, `run_uefi_q35`) attaches `target/alpine-xfce/xfce-rootfs.ext4` as the read-only `gui0` drive instead of `target/alpine-gui/gui-rootfs.ext4`. The guest only mounts a template volume whose probe marker matches the cmdline — `hvos_gui=xfce` looks for `/usr/bin/xfce4-session`, `hvos_gui=openbox` for `/usr/bin/openbox` — so the two templates never shadow each other (`cargo xtask build-alpine-xfce` must have been run first).
- **`HVOS_GUI_TEMPLATE=debian`** (card 44.0): attaches `target/debian-trixie/trixie-rootfs.ext4` as the read-only `gui0` drive instead, so `vm-template clone debian-13 work` / `vm-app-create <name> debian-13` AppVMs overlay the Debian `glibc` rootfs (`hvos_tpl=debian` `lowerdir`) with their persistent CoW upper layer and `/home` slice on `persist0`.
- **`HVOS_AUDIO_BACKEND=<none|pa|pipewire|sdl|alsa>`** (card 42.2): overrides the AC97 `-audiodev` probe. Interactive runs (`--qemu-arg -display --qemu-arg gtk`) auto-probe `pa` → `pipewire` → `sdl` → `alsa` (checking the runtime sockets and that this QEMU was built with the backend) and fall back to `none`; scripted headless runs keep `-audiodev none` so gates stay hermetic.
- **`HVOS_AUDIO=<sdl|dummy|none>`** (`hvos-run` shell helper): selects the interactive QEMU AC97 audio mode without WSLg SDL2 crashes — `HVOS_AUDIO=dummy hvos-run` (or `none`) sets `SDL_AUDIODRIVER=dummy` and `-audiodev none,id=snd0`, while `HVOS_AUDIO=sdl` uses SDL2 (falling back to `SDL_AUDIODRIVER=dummy` when `/mnt/wslg/PulseServer` is absent).

---

## 4. Interactive Graphical Desktop Controls

Live desktop commands (`vm-desktop`, `vm-desktop-live`, `vm-term-desktop`, `vm-net-desktop`, `vm-alpine-desktop`) composite two side-by-side guest panes under a top status bar with a hardware cursor sprite:

- **Flags**:
  - `--persist`: attach writable persistent ext4 disk slots `0` (`domA`) and `1` (`domB`) so filesystem changes survive pane respawns.
  - `--font-scale 1|2`: select `8x16` (`1`) or `16x32` HiDPI (`2`) glyphs in `hvos-fbterm` panes (`Ctrl+=` / `Ctrl+-` also toggles at runtime).
  - `--self-test`: run automated verification and exit cleanly.
  - `--uplink-test` (`vm-net-desktop` only): require SLIRP uplink traffic in `--self-test`.
- **Window Focus**:
  - `F1`: focus left pane (`domA`).
  - `F2`: focus right pane (`domB`).
  - `Alt+Tab`: cycle focus between panes.
  - `Ctrl+1..4`: switch focus to the Nth active browser-style tab (`[1: WORK]`, `[2: VAULT]`, `[3: DEV]`, ...).
  - `Ctrl+Tab`: toggle between `Tabbed` view (active tab maximized below the top bar; background tabs stay running with hidden viewports) and `Split` view (active tabs tiled side-by-side).
  - `Ctrl+T`: dynamically open a new `WORK` AppVM tab (up to 4 tabs, auto-assigning free IP `10.0.2.15..18` and `NetSwitch` port).
  - `Ctrl+Shift+T`: instantaneously open a pre-warmed ephemeral disposable tab (`@dispvm` / `[DISP]`, amber border, `CAP_NET_PEER` revoked, zero NVMe persistence).
  - `Ctrl+Shift+D`: open a dedicated ephemeral `1264x752` `fbDOOM` tab (`doom-tab`).
  - `Ctrl+N` / `[+ TAB]` click: open the centered Cyber-Druid `[+ TAB]` launcher overlay (`[1] Work`, `[2] Vault`, `[3] Gui`, `[4] Disp`, `[Esc] Cancel`) to spawn a new tab directly from the desktop. Inside the modal use `Up`/`Down` to move the highlighted row and `Enter` (or `KP Enter`) to activate it, `1`-`4` to pick a row directly, or left-click the row; the popup is torn down before the new tab is spawned, so it never overlaps the new tab's `Booting [...]` splash. The launcher never forwards keys/clicks to the focused guest.
  - `Ctrl+W`: cleanly close the currently focused AppVM tab, flushing dirty NVMe sectors if persistent (or destroying immediately with zero writeback for `[DISP]` tabs) and releasing its `NetSwitch` port and frames.
  - **Mouse click**: clicking inside a pane focuses it and forwards pointer coordinates.
- **Top-Bar Compartment Controls (card 45.2 / interactive daily-driver mode)**:
  - `Ctrl+Shift+P` / `Ctrl+Shift+N` / `VPN` badge click: toggle `sys-vpn` (`VPN:DN` <-> `VPN:UP`) live with `sec-audit` logging (`vpn-up`/`vpn-down`), even when no `bootfile=wg:<port>` is present (`Ctrl+Shift+P` avoids GTK/WSLg window-manager conflicts with `Ctrl+Shift+N`).
  - `Ctrl+Shift+B` / `[+ DEB]` pill click: spawn an interactive `debian-13` (`glibc`) volatile CoW AppVM tab (`hvos_cow_phase=shell hvos_live_net=1`) configuring `eth0` (`10.0.2.17/24`) + `/etc/resolv.conf` and launching `/bin/bash -i` on `ttyS0`.
  - `Ctrl+Shift+U` / `USB` badge click: toggle `sys-usb` token (`1:2`) attach/detach on the focused tab (trust-zone policy enforced).
  - `Ctrl+Shift+M` / `SND` badge click: toggle global audio mixer mute (`SND:ON` <-> `SND:MUTE`).
- **Secure Clipboard (`dom0`-brokered)**:
  - `Ctrl+Shift+C`: latch the focused domain's staged clipboard into the hypervisor global slot (`Hc::DomClipboardOp` `CLIP_OP_COPY` + `CLIP_OP_LATCH`, tagged with its trust zone) and show `[CLIP: <ZONE> <N>B]` on the status bar.
  - `Ctrl+Shift+V`: authorize a single-use paste from the global clipboard into the focused domain (trust-zone ACL enforced in the hypervisor, auto-wipe on consumption), typing the sanitized text into the focused guest and clearing the badge.
  - `Ctrl+Shift+X`: immediately zero the hypervisor global clipboard and all per-domain staging buffers (`CLIP_OP_WIPE`).
- **Detach & Exit Keys**:
  - `Ctrl+Shift+Q`: **detach** from the live graphical desktop back to `dom0>` while keeping `[GUI]`/`[VAULT]`/`[DISP]` domains (and their NVMe/persist slots) running in the background; resume with `dom0> vm-attach` or tear down with `dom0> vm-session-stop`. Never forwarded to guests and never shuts down QEMU.
  - `Ctrl+Shift+E`: shut down and fully tear the desktop session down (flush dirty NVMe sectors, destroy the domains, release all frames) and return to `dom0>`.
  - `Ctrl+Alt+Q`: legacy full teardown of the live desktop (same cleanup as `Ctrl+Shift+E`; never forwarded to guests).
  - `Ctrl-]`: detach from `vm-linux-live` back to `dom0>`.
  - `Ctrl-A` then `X`: terminate QEMU immediately when using `-serial mon:stdio`.

---

## 5. `dom0>` Shell Command Reference

### Built-in Commands
- `help`: list grouped daily-driver operator commands (`Desktop & Tabs`, `Templates & Snapshots`, `Packages & Security`, `System & Diagnostics`); `help --tests` (or `help all`) prints the full `*-test` / `*-probe` / `*-bench` verification suite.
- `quit` / `exit`: shut down `dom0` cleanly and exit QEMU (`isa-debug-exit`).

### System & Diagnostics
- `sys-info`: show hypervisor ABI, CPU, and memory summary.
- `smp-probe`: query online CPU count and APIC IDs via `Hc::SmpInfo` (`HVOS_SMP_OK`).
- `vm-smp-test`: spawn two CPU-bound flat domains concurrently across distinct AP cores via `Hc::DomSmpRun`, verify distinct host APIC IDs, and tear down cleanly (`HVOS_VM_SMP_OK`).
- `vm-madt-smp-test`: create a `2-vCPU` domain via `Hc::DomSetVcpus`, verify dedicated 4 KiB VMCBs (`vcpu 0` `RUNNABLE`, `vcpu 1` `WAIT_SIPI`) and `2` enabled LAPIC entries in the guest ACPI MADT, then destroy with zero leaked frames (`HVOS_GUEST_MADT_SMP_OK`).
- `vm-guest-ipi-test`: boot a `2-vCPU` bare-metal guest where `vcpu 0` sends `INIT-SIPI-SIPI` (`0x8000`, vector `0x08`) to wake `vcpu 1`, `vcpu 1` increments a shared atomic counter and sends fixed IPI `0x41` back to `vcpu 0`, and both halt cleanly with zero leaked frames (`HVOS_GUEST_IPI_OK`).
- `vm-alpine-smp-test`: boot a `2-vCPU` Alpine Linux domain under `-smp 4 -m 1536M` with parallel physical-core vCPU scheduling, verify `nproc == 2` (`/sys/devices/system/cpu/online == 0-1`) and 2-worker parallel computation (`HVOS_LINUX_SMP_OK nproc=2`), then destroy with zero leaked frames (`HVOS_ALPINE_SMP_TAB_OK`).
- `sec-audit`: display denied capability/policy events from the kernel security audit ring buffer (`Hc::DomSetCaps` `CAPS_AUDIT_READ`).
- `sec-cap-test`: revoke `CAP_GRANT_OFFER` on a guest domain, verify `GrantOffer` returns `-EPERM` and emits a `sec-audit` entry, restore `CAP_ALL` and verify `GrantOffer` succeeds (`HVOS_SEC_CAP_OK`).
- `vm-clipboard-test`: boot Alpine `domA` and `domB`, verify `domB` cannot read `domA`'s clipboard directly, verify `CAP_CLIPBOARD_IN` denial + `sec-audit`, restore capability, paste one-shot via `dom0` `GlobalClipboard`, and tear down cleanly (`HVOS_CLIPBOARD_OK`).
- `clipboard-policy-test`: create three tiny flat domains `WORK` (`clip-work`), `VAULT` (`clip-vlt`), and `DISP` (`clip-disp`) with `dom0`-staged payloads and drive `Hc::DomClipboardOp` to verify trust-zone ACL clipboard policy: unprompted cross-domain read denied, WORK -> latch -> VAULT single-use paste succeeds and auto-wipes the global buffer (second paste without re-latch returns `-ENOENT`), DISP -> VAULT without override denied (`-EPERM`), DISP -> VAULT with override allowed, STATS and WIPE work, and zero leaked frames (`HVOS_CLIPBOARD_POLICY_OK`).
- `clipboard status`: print the latched hypervisor global clipboard state (source domain, trust zone, byte length, latch/paste/deny counters) via `Hc::DomClipboardOp` `CLIP_OP_STATS`.
- `clipboard wipe`: zero the hypervisor global clipboard and every per-domain staging buffer via `Hc::DomClipboardOp` `CLIP_OP_WIPE` and reset the `[CLIP: <ZONE> <N>B]` status-bar badge.
- `vm-clipboard-hotkey-test`: drive the `Ctrl+Shift+C` / `Ctrl+Shift+V` / `Ctrl+Shift+X` hotkey broker end-to-end with three flat domains (`[WORK]`, `[VAULT]`, `[DISP]`) — `[WORK]` stages a sentinel, `Ctrl+Shift+C` latches it with its trust zone, `[DISP]` cannot read it (`-EPERM`, and the denial does not consume the buffer), focus switches to `[VAULT]`, `Ctrl+Shift+V` delivers the exact sentinel and auto-wipes the global buffer, `Ctrl+Shift+X` zeroes everything, and teardown verifies zero leaked frames (`HVOS_CLIPBOARD_HOTKEY_OK`).
- `policy-list`: display `qrexec`-style `(src, dst, service) -> allow|deny` policy rules (default-deny).
- `policy-set <src_dom> <dst_dom|dispvm> <service> <allow|deny>`: add or update a `qrexec` policy rule in `dom0` (use `dispvm` as destination for `hvos.OpenInDispVM`).
- `fw-rule list`: list the default-deny per-zone `sys-firewall` egress policy (numbered rules, `[default]`/`[custom]`, zone/dom source, action, `tcp`/`udp`/`any`, destination CIDR, port).
- `fw-rule add <zone|dom_id> <allow|deny> <tcp|udp|any> <dst_cidr|any> <port|any>`: append a custom egress rule overriding the built-in zone defaults (e.g. `fw-rule add DISP allow tcp 203.0.113.10/32 22`); default-deny remains for unmatched packets.
- `fw-rule del <idx>`: delete the 1-based rule index shown by `fw-rule list`.
- `fw-rule reset`: restore the shipped default-deny zone rule set (WORK/GUI/DEV/DISP allow external DNS `53` + HTTP/HTTPS `80/443`, block RFC1918 LAN `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` and link-local `169.254.0.0/16` except gateway DNS/DHCP `10.0.2.2/3`; VAULT deny-all air-gap).
- `vm-copy <src_dom> <dst_dom> <src_path> [dst_path]`: `dom0`-brokered file transfer (`hvos.Filecopy`) over `virtio-vsock` port `1236` enforcing `RpcPolicyTable` + `CAP_FILE_XFER` (`HVOS_VMCOPY_OK`).
- `send-file <src_dom> <dst_dom> <path> [--force-override]`: stage a transfer through the hypervisor inter-VM file diode (`Hc::DomFileDiodeOp`) — `dom0` has no host filesystem so `<path>` supplies the filename, the payload is the sanitized basename, and the directional trust-zone ACL (`WORK -> VAULT` requires explicit `dom0` authorization, `DISPOSABLE -> VAULT` requires `--force-override`) plus SHA-256 verification and single-use auto-wipe are enforced in the hypervisor (`HVOS_SEND_FILE_OK`).
- `vm-file-diode-test`: drive the policy-gated inter-VM file diode end-to-end with three tiny flat domains (`[WORK]`, `[VAULT]`, `[DISP]`) — `[WORK]` stages a 64 KiB payload, an unprompted `[DISP]` read is denied (`-EPERM`), `dom0` authorizes `[WORK] -> [VAULT]` and `[VAULT]` receives the exact bytes with a matching SHA-256 and the staging buffer auto-wipes (second receive `-ENOENT`), `[DISP] -> [VAULT]` without `--force-override` is denied (`-EPERM`) and succeeds with it, and teardown verifies zero leaked frames (`HVOS_FILE_DIODE_OK`).
- `vm-open-dispvm <src_dom> <src_path>`: `qrexec` `hvos.OpenInDispVM` action — enforces `(src_dom, dispvm, "hvos.OpenInDispVM")` policy + `CAP_FILE_XFER`, pulls `<src_path>` via `virtio-vsock` port `1236`, spawns/promotes a fresh `[DISP]` tab, streams the file into `/home/user/QubesIncoming/dom<src>/<filename>`, and focuses the disposable tab (`HVOS_OPEN_IN_DISPVM_OK`).
- `vm-qrexec-test`: boot `CAP_NET_PEER`-isolated Alpine `domA` and `domB`, verify default-deny blocks `vm-copy`, allow `(domA, domB, hvos.Filecopy)`, transfer `/tmp/secret.txt` into `/home/user/QubesIncoming/dom<src>/secret.txt`, verify contents, and tear down cleanly (`HVOS_QREXEC_OK`).
- `vm-tabs-test`: spawn 3 tabbed graphical domains (`WORK`, `VAULT`, `DEV`), cycle `Ctrl+1..3` (`TabSelect`) and `Ctrl+Tab` (`Split` <-> `Tabbed` view mode) through `HidBridge`, verify non-zero flushed pixels and top tab-bar rendering, and tear down all 3 domains with zero leaked frames (`HVOS_TABS_OK`).
- `tab-open [work|vault|dev|gui|disp] [cli|xorg|doom] [--persist]`: dynamically open a new AppVM tab (up to 4) with selectable workload profile (`cli|xorg|doom`; defaults: `gui -> xorg`, `disp -> doom`, `work/vault/dev -> cli`, attaching `gui-rootfs.ext4` on `/dev/vdb` for `xorg`/`doom`), unique guest IP `10.0.2.15..18`, trust-zone `DomCaps` (`gui` = `256 MiB` / `2 vCPUs` at native `1264x752`, `CAP_NET_PEER` revoked), optional NVMe-backed `PersistDisk` slot, and immediate focus.
- `tab-close [tab_idx]`: cleanly close the targeted (1-based) or currently focused AppVM tab, flushing dirty NVMe sectors if persistent and reclaiming its `NetSwitch` port and 4 KiB frames.
- `vm-tab-lifecycle-test`: start with 1 `WORK` tab (`10.0.2.15`), dynamically open `VAULT` (`10.0.2.16`, air-gapped) and `DEV` (`10.0.2.17`), verify distinct DHCP leases, `DomCaps` isolation, and non-zero pixels, close `VAULT` via `Ctrl+W`, verify `WORK`/`DEV` stay responsive, open a new tab via `Ctrl+T` reusing `10.0.2.16`, and close all tabs with zero leaked frames (`HVOS_TAB_LIFECYCLE_OK`).
- `dispvm-open`: instantaneously promote a pre-warmed ephemeral disposable VM from `DispVmPool` (or spawn one on demand) into the next free tab (`[N: DISP]`) with `CAP_NET_PEER` revoked and zero NVMe writeback.
- `vm-dispvm-test`: pre-warm a standby disposable VM via `DispVmPool`, open it via `Ctrl+Shift+T`, verify instant handoff + `CAP_NET_PEER` revocation, write `/tmp/disp_secret.txt`, close via `Ctrl+W` (zero NVMe flush), open a second disposable tab and verify `/tmp/disp_secret.txt` does not exist (`HVOS_DISP2_CLEAN`), and tear down with zero leaked frames (`HVOS_DISPVM_OK`).
- `vm-alpine-desktop --tabs [--font-scale 1|2]`: launch the interactive browser-tabbed workstation defaulting to full-tab `1264x752` 1:1 `ViewMode::Tabbed` (`font_scale = 1` crisp `8x16` VGA font; `[1: WORK]` on NVMe slot 0, `[2: VAULT]` on NVMe slot 1) with `Ctrl+1..4`, `Ctrl+Tab` (toggling `Tabbed`/`Split` with 1:1 `DomGpuMode` sync), `Ctrl+T`, `Ctrl+Shift+T`, `Ctrl+W`, `Ctrl+Shift+C/V`, and `Ctrl+Shift+Q` / `Ctrl+Alt+Q` clean return to `dom0>`.
- `vm-alpine-desktop --tabs-test`: full tabbed workstation integration test on `-smp 4` + bare-metal NVMe — boots persistent `Tab 1 [WORK]` (slot 0) and air-gapped `Tab 2 [VAULT]` (slot 1) in `600x700` HiDPI panes, cycles `Ctrl+Tab` and `Ctrl+1`/`Ctrl+2`, verifies default-deny blocks `vm-open-dispvm`, permits `(work, dispvm, hvos.OpenInDispVM)` to open `Tab 3 [DISP]` with `/tmp/untrusted.txt`, closes `DISP` via `Ctrl+W` (zero NVMe writeback), flushes `WORK` and `VAULT` to NVMe, and tears down cleanly (`HVOS_ALPINE_TABS_OK`).
- `sys-net-test`: spawn unprivileged `sys-net` (`CAP_NET_DRV`) with grant-backed `hvchan` packet rings, verify `HostNetIo` is denied and audited (`cap=0x40`) for domains without `CAP_NET_DRV`, route an Alpine `WORK` tab's DHCP + HTTP request through `sys-net`, and tear down with zero leaked frames (`HVOS_SYSNET_OK`).
- `host-e1000e-probe`: probe the bare-metal PCIe Intel `e1000e` (`8086:10D3`) Ethernet controller via `Hc::HostNetIo`, verify MAC/link-up, transmit an ARP probe to `10.0.2.2`, verify RX reply, and print `HVOS_HOST_E1000E_OK`.
- `sys-net-dhcp-test`: run RFC 2131 `DhcpClient` + dynamic ARP router discovery in `sys-net` over `e1000e` on a non-default subnet (`192.168.76.0/24`), configure `NetSwitch` L3 SNAT/DNAT + upstream DNS propagation, route a `WORK` tab HTTP fetch through `sys-net`, and tear down with zero leaked frames (`HVOS_SYSNET_DHCP_OK`).
- `sys-net-restart`: cleanly destroy the active `sys-net` driver domain, reclaim its `hvchan` grant page and frames, spawn a fresh `sys-net` (`CAP_NET_DRV`), re-run DHCP + ARP gateway discovery over `e1000e` (or `virtio-net`), and reattach active `TabSession` network ports without interrupting running `WORK` or `VAULT` tabs.
- `sys-firewall-restart`: destroy and respawn the unprivileged `sys-firewall` egress compartment (`CAP_ALL`, no `CAP_NET_DRV`) while preserving the active `fw-rule` policy; `vm-session-stop` also tears down any persistent `sys-firewall` compartment cleanly.
- `sys-firewall-test`: end-to-end egress gate — spawns unprivileged `sys-firewall` between `NetSwitch` AppVM ports and `sys-net`, verifies `[WORK]` HTTP + DNS (TCP/UDP `53`) to a non-RFC1918 destination succeeds, `[DISP]` blocked port (`TCP 22`) and RFC1918 LAN probe (`10.0.2.100`) are dropped and recorded in `sec-audit`, `fw-rule add` permits the blocked port, `fw-rule reset` restores default-deny, `[VAULT]` stays air-gapped, and both domains tear down with zero leaked frames (`HVOS_FIREWALL_OK`). Run the QEMU gate with `HVOS_SLIRP_EXT=1` so SLIRP uses non-RFC1918 `203.0.113.0/24` with host responders.
- `vm-live-net-test` (card 45.0): live desktop internet + CMOS RTC gate — starts unprivileged `sys-net` (DHCP lease + gateway MAC) and `sys-firewall`, boots `[1: GUI]` (`hvos_livetest=gui hvos_live_net=1`) on port 0, `[2: WORK]` (`hvos_livetest=work hvos_live_net=1`) on port 1 and `[VAULT]` (`hvos_livetest=vault`) on port 2, and pumps `AppVM -> sys-firewall -> sys-net -> SLIRP`. Each guest `/init` syncs the wall clock from the host CMOS RTC (`hvos_rtc=<unix_epoch>`, `HVOS_RTC_OK`), brings `eth0` + `/etc/resolv.conf` up (static SLIRP lease `10.0.2.<14+port>`, gw `10.0.2.2`, dns `10.0.2.3`, `HVOS_LIVE_NET_OK`), and fetches `http://203.0.113.10/`; WORK also probes blocked port `22` and RFC1918 `10.0.2.100` (both must fail closed and be audited as `fw-deny` rows), `[VAULT]` stays air-gapped, and everything tears down with `mem: free=` before == after (`HVOS_LIVENET_OK`). Run with `HVOS_SLIRP_EXT=1` for the non-RFC1918 responders.
- `vpn-status`: report the `sys-vpn` WireGuard tunnel compartment state — `up (sys-vpn d<id>, WireGuard tunnel)` when the unprivileged tunnel domain is running, or `down (kill-switch engaged)` when it is not (then VPN-routed-zone egress is fail-closed).
- `vpn-up`: start the unprivileged `sys-vpn` WireGuard tunnel compartment (`CAP_ALL`, no `CAP_NET_DRV`) inserted before `sys-firewall`/`sys-net`; VPN-routed zones (`[WORK]`/`[DISP]`/`[GUI]`/`[DEV]`) then egress through the full chain `AppVM -> sys-vpn -> sys-firewall -> sys-net` with WireGuard-style `type`/counter framing + ChaCha20-Poly1305 encapsulation.
- `vpn-down`: tear down the `sys-vpn` tunnel. The fail-closed **kill-switch** engages immediately: zero cleartext VPN-routed-zone frames may reach `sys-firewall`/`sys-net`, and every blocked leak is logged to `sec-audit` as `vpn-deny` (`op_code=0x4302`).
- `sys-vpn-restart`: destroy and respawn the unprivileged `sys-vpn` tunnel domain (returning to the kill-switched state until `vpn-up`).
- `sys-vpn-test`: end-to-end WireGuard tunnel + kill-switch gate — `vpn-up` tunnels `[WORK]` HTTP/DNS through `sys-vpn -> sys-firewall -> sys-net`; `vpn-down` fails closed (zero cleartext to `sys-net`, leaks audited); `vpn-up` restores egress; clean teardown with zero leaked frames (`HVOS_VPN_OK`).
- `crypt-status`: report the `persist0` at-rest encryption state — `crypt-status: state=<locked|unlocked> cipher=ChaCha20-Poly1305 slices=<N> verified=<n> failed=<n> key=<present|zeroized>`. Encrypted `persist0` slices (AppVM `/home` + CoW overlay) are **locked by default** at boot: while locked, every read/write of an encrypted slice fails closed (`VIRTIO_BLK_S_IOERR`) and audited `crypt-locked` (`sec-audit`), so a guest cannot mount its `/home` until unlocked.
- `crypt-unlock <passphrase>`: derive the 256-bit volume key from `<passphrase>` (fixed ChaCha20 keyed hash), verify the volume header MAC (`HVOSCRYPTV01`) and register the encrypted slices. A wrong passphrase or corrupt header fails closed (`error: crypt-unlock: volume header verification failed`) and leaves the volume locked; a successful unlock is audited (`crypt-unlock`).
- `crypt-lock`: zeroize the in-memory volume key material and re-engage the locked-by-default state (`crypt-lock` audit).
- `crypt-test`: end-to-end at-rest encryption gate — `crypt-status` starts `locked`; booting a `[WORK]` AppVM on the locked encrypted slices fails closed (`HVOS_CRYPT_LOCKED_OK`); encrypts the `persist0` slot-0 CoW + `/home` slices (`ChaCha20-Poly1305` ciphertext + per-sector Poly1305 tag sidecar); `crypt-unlock` verifies the header; a booted AppVM writes `/home/crypt-secret.txt` (`HVOS_CRYPT_WRITE_OK`); dom0 scans the raw `persist0` sectors confirming zero plaintext marker leak (`leak=0`); tampering a raw ciphertext byte is rejected by the Poly1305 tag check (`crypt-tamper` audit, `failed` counter); a respawn confirms `/home` persisted across restart (`HVOS_CRYPT_PERSIST_OK`); `crypt-lock` zeroizes the key; teardown returns `mem: free=` to baseline (`HVOS_CRYPT_OK`).
- `poweroff`: orderly multi-domain teardown — stop the detached desktop session (active AppVMs), `sys-usb`, `sys-vpn`, `sys-firewall`, `sys-net`, destroy any leftover domains, zeroize the at-rest crypt keys, then request the hypervisor shutdown (`Hc::Shutdown`), which performs an ACPI `S5` soft-off (`SLP_TYPa | SLP_EN` to `PM1a_CNT` `0x604`/`0xB004`) with an ISA debug-exit fallback (`0xF4`). Prints `poweroff: stopped session=... infra=... apps=... crypt=locked free=... -> ACPI S5` then `bye`.
- `usb-ls`: list USB devices enumerated and held by the unprivileged `sys-usb` compartment — `usb-ls: <bus:dev> <vid:pid> class=<HID|mass-storage|vendor|...> <description> attached=<sys-usb|dN>` (lazily starts `sys-usb` if not yet running). Devices include the QEMU xHCI test fixtures (`096e:0853` FIDO2/U2F security key, `46f4:0001` USB mass-storage, `0627:0003` QEMU USB keyboard).
- `usb-attach <dom_id|zone> <bus:dev>`: proxy/assign a USB device from `sys-usb` to the target AppVM (`<dom_id>` or a zone alias `work`/`vault`/`disp`/`dev`). `[VAULT]` and `[WORK]` are allowed and the device descriptor is pushed into the AppVM's vsock inbox (`hvos-filexfer recv` writes `/tmp/hvos-usb-attached`); untrusted `[DISP]` is denied by default (`-EPERM`) and every attach/deny is logged to `sec-audit` (`usb-attach` / `usb-deny`).
- `usb-detach <bus:dev>`: revoke the device from its AppVM, return it to `sys-usb`, and record a `sec-audit` `usb-detach` entry.
- `usb-policy <status|allow disp|deny disp>`: show or toggle the explicit `[DISP]` USB attachment override (`usb-policy: disp=deny` by default; `allow disp` permits `[DISP]` attaches).
- `sys-usb-restart`: cleanly detach active USB devices, destroy and respawn the unprivileged `sys-usb` compartment (which re-enumerates and re-registers the QEMU xHCI/USB test devices), with zero leaked frames; `vm-session-stop` also stops a persistent `sys-usb`.
- `sys-usb-test`: end-to-end `sys-usb` gate — `usb-ls` enumerates the QEMU xHCI/USB devices inside `sys-usb`; `usb-attach` to `[DISP]` is denied and audited; `usb-attach` to `[VAULT]` succeeds and to a real `[WORK]` AppVM exposes the device inside the guest (`HVOS_GUEST_USB_EXPOSED dev=1:2 ...`); `usb-detach` revokes cleanly; `sys-usb-restart` re-enumerates with `mem: free=` before == after and zero `TRACE_FAULT` (`HVOS_USB_OK`).
- `vm-alpine-desktop --sysnet-test`: crash-isolated `sys-net` hot-restart resilience test on `-smp 4 -m 1024M` + 280 MiB NVMe + `e1000e` (`192.168.76.0/24`) — boots `sys-net` alongside persistent `Tab 1 [WORK]` (NVMe slot 0) and air-gapped `Tab 2 [VAULT]` (NVMe slot 1), verifies `WORK` HTTP and `VAULT` air-gap, kills and hot-restarts `sys-net` mid-session (`NetVmSession::restart`), verifies `WORK` regains HTTP through the newly spawned `sys-net` while `VAULT` stays air-gapped and both tabs preserve state (`HVOS_SYSNET_RECOVERY_OK`), flushes NVMe, and tears down with zero leaked frames.
- `vm-gui-profile-test`: spawn a `256 MiB` `[GUI]` tab at `1264x752` alongside a `64 MiB` `[VAULT]` tab under `-m 1536M`, verify guest `MemTotal >= 240000 kB` and pointer movement/click delivery to `/dev/input/event0`, and close both tabs with zero leaked frames (`HVOS_GUI_PROFILE_OK`).
- `vm-alpine-xorg-test`: spawn a `256 MiB` `[GUI]` tab at `1264x752` with `hvos_gui=openbox`, verify `HVOS_XORG_OPENBOX_OK` and non-zero desktop pixels blitted into `Gpu2d`, and close the tab with zero leaked frames (`HVOS_XORG_TAB_OK`).
- `vm-gui-disk-test`: spawn a `2-vCPU` `[GUI]` tab with `gui-rootfs.ext4` attached read-only on `/dev/vdb`, verify `/mnt/gui` mounts read-only with `/mnt/gui/usr/share/doom/freedoom1.wad` (`HVOS_GUI_ROOTFS_MOUNT_OK`), and close the tab with zero leaked frames (`HVOS_GUI_DISK_TAB_OK`).
- `vm-real-xorg-test`: spawn a `2-vCPU` `256 MiB` `[GUI]` tab with `gui-rootfs.ext4` on `/dev/vdb`, verify real `Xorg :0` + `Openbox` + `xterm` + `PCManFM` start (`HVOS_REAL_XORG_SESSION_OK`), inject mouse move + keystroke via `HidBridge`, verify non-zero scanout frames (`px > 0`), and close the tab with zero leaked frames (`HVOS_REAL_XORG_TAB_OK`).
- `doom-tab`: open an ephemeral `1264x752` tab booting `hvos_gui=doom` (`fbDOOM` + `freedoom1.wad` or `/bin/hvos-doom` offline harness; also bound to `Ctrl+Shift+D` in `live-gui`).
- `vm-doom-test`: launch `doom-tab`, verify `HVOS_FBDOOM_OK` and rendered pixels in `Gpu2d`, inject `Enter`/`Space` via `HidBridge`, verify `HVOS_FBDOOM_INPUT_OK` and updated framebuffer output, close the tab via `Ctrl+W`, and assert zero leaked frames (`HVOS_DOOM_TAB_OK`).
- `vm-real-doom-test`: open `[DISP]` with `gui-rootfs.ext4` attached on `/dev/vdb`, verify real `fbdoom` loads `freedoom1.wad` (`HVOS_REAL_DOOM_WAD_OK`), inject `Enter` + movement keys via `HidBridge`, verify `>50000` painted scanout pixels, close via `Ctrl+W`, and assert zero leaked frames (`HVOS_REAL_DOOM_TAB_OK`).
- `vm-alpine-desktop --gui [--font-scale 1|2]`: launch the interactive multi-tab GUI workstation (`Tab 1 [GUI]` `256 MiB` Openbox X11 on NVMe slot 0 + `Tab 2 [VAULT]` `64 MiB` air-gapped on NVMe slot 1 in `ViewMode::Tabbed` at `1264x752`, `Ctrl+Shift+D` for `fbDOOM`). `Ctrl+Shift+Q` **detaches** back to `dom0>` while keeping `[GUI]`/`[VAULT]`/`[DISP]` domains alive; `Ctrl+Shift+E` shuts the session down and tears it down.
- `vm-attach [--ticks N]` (card 42.0): re-enter the compositor loop of a detached desktop session, immediately redrawing the tab bar and focused pane. `--ticks N` runs `N` compositor slices and detaches again (scripted tests). Prints `error: vm-attach: no detached desktop session` when no session exists.
- `vm-session-stop` (card 42.0): tear a detached desktop session down from `dom0>` — flush dirty NVMe sectors, destroy the `[GUI]`/`[VAULT]`/`[DISP]` domains, release the persist slots, and return all frames.
- `desktop-detach-test` (card 42.0): end-to-end detach/attach/stop lifecycle — launch `[GUI]`+`[VAULT]` → detach (both domains verified alive via `domain_alive` + `vm-template list`) → `vm-attach --ticks 10` → `vm-session-stop` → `vm-attach` reports no session → `mem: free=` before == after with zero `TRACE_FAULT` (`HVOS_DESKTOP_DETACH_OK`).
- `gpu-dirty-rect-test` (card 42.1): dirty-rect `virtio-gpu` scanout fast path — boot a graphical `[WORK]` guest that paints one full frame, settles, then reports an isolated `64x48` damage update at `(120, 96)`; consume it with `FOCUS_TAKE_DIRTY_RECT`, verify the bounded rect matches `PerfStats.dirty_*`, prove `FOCUS_BLIT_RECT` restores exactly the requested viewport rectangle (whole-framebuffer checksum returns to baseline, rows below untouched), check edge clipping and invalid-domain/`-EINVAL` rejection, and tear down with `mem: free=` before == after and zero `TRACE_FAULT` (`HVOS_GPU_DIRTY_RECT_OK`).
- `vm-xfce-desktop [--ticks N]` (card 42.2): the full XFCE4 + Firefox ESR desktop — launches `Tab 1 [GUI]` from the `alpine-xfce` template (`hvos_gui=xfce`, `xfce-rootfs.ext4` read-only on the `gui0` slot, `1024 MiB`, 2 vCPUs, `SND_ATTACH`) plus a persistent networked `Tab 2 [WORK]`, then enters the detachable compositor (`Ctrl+Shift+Q` detaches, `dom0> vm-attach` resumes, `Ctrl+Shift+E` / `vm-session-stop` tears down; `--ticks N` bounds a scripted run before detaching). Launch the host with `HVOS_GUI_TEMPLATE=xfce` so `xfce-rootfs.ext4` is the attached template; the guest bind-merges the template's `/usr` + `/etc` over the Alpine guest root, starts `dbus-daemon --system` and `startxfce4` on Xorg `:0`, and prints `HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1`.
- `xfce-desktop-test` (card 42.2): boot `[GUI]` (`1024 MiB`, 2 vCPUs, `xfce-rootfs.ext4` + `SND_ATTACH`) with `hvos_gui=xfce`, wait for the guest's `HVOS_REAL_XFCE_SESSION_OK` (Xorg `:0` painting, `xfce4-session`, `xfce4-panel`, `xfwm4`, `/usr/bin/firefox-esr` present), verify non-zero scanout frames reached `virtio-gpu`, tear down, and assert `mem: free=` before == after with zero `TRACE_FAULT` (`HVOS_XFCE_DESKTOP_OK`). Needs `HVOS_GUI_TEMPLATE=xfce`. The `alpine-xfce` template pre-bakes `gschemas.compiled` and `loaders.cache` into the image at build time so the guest uses them directly instead of rebuilding caches in tmpfs on every boot.
- `vm-alpine-desktop --gui-test`: full multi-tab GUI workstation integration test on `-smp 4 -m 1536M` + 280 MiB NVMe — boots `Tab 1 [GUI]` (`256 MiB`, Openbox X11, NVMe slot 0), `Tab 2 [VAULT]` (`64 MiB`, air-gapped, NVMe slot 1), and `Tab 3 [DISP]` (`fbDOOM`, pure-RAM ephemeral), cycles `Ctrl+1..3` + `Ctrl+Tab`, verifies `Ctrl+Shift+C/V` clipboard paste into `[GUI]` while `[VAULT]` stays air-gapped, closes `DISP` via `Ctrl+W` (zero NVMe writeback), flushes NVMe on `GUI` and `VAULT`, and tears down with zero leaked frames (`HVOS_ALPINE_GUI_WORKSTATION_OK`).
- `vm-alpine-desktop --apps-test`: concurrent real multi-app workstation gate on `-smp 4 -m 1536M` + 280 MiB NVMe — boots `Tab 1 [GUI]` (`2 vCPUs`, `256 MiB`, `TabProfile::Xorg` -> real `Xorg :0` + `Openbox` + `xterm` + `PCManFM`, NVMe slot 0), `Tab 2 [VAULT]` (`1 vCPU`, `64 MiB`, `TabProfile::Cli`, air-gapped, NVMe slot 1), and `Tab 3 [DISP]` (`1 vCPU`, `64 MiB`, `TabProfile::Doom` -> real `fbdoom` + `freedoom1.wad`, pure RAM), verifies `HVOS_REAL_XORG_SESSION_OK`, `VAULT` air-gap + clipboard deny, `HVOS_REAL_DOOM_WAD_OK` + live input, `Ctrl+W` close of `[DISP]` with zero NVMe writeback, NVMe dirty flush on `[GUI]` and `[VAULT]`, and zero leaked frames (`HVOS_REAL_APPS_WORKSTATION_OK`).
- `mem`: print free and total 4 KiB physical frames.
- `cpuid`: query the hypervisor CPUID signature leaf (`0x40000000`).
- `pci-ls`: list PCI bus 0 devices visible to `dom0`.
- `desktop-layout-test`: verify `desktop_pane_rects` for `1280x800`, `1920x1080`, and the active host framebuffer (`HVOS_DESKTOP_1080P_OK`).

### Domain Lifecycle & IPC
- `vm-create <hello|npf|spin|echo-svc|irq-echo> [name]`: create a minimal domain.
- `vm-list`: list domains and their states.
- `vm-run [id]`: run ready domains (or a specific domain ID).
- `vm-kill <id>`: destroy a domain and free its memory frames.
- `chan-ping <id> <text>`: send text to an `echo-svc` domain over its `hvchan` grant channel.
- `irq-ping <id> <text>`: send text to an `irq-echo` domain and wake it with a virtual interrupt.
- `virtio-test`: run a domU that exercises `virtio-blk` and `virtio-console`.

### Linux Guests, Storage & Persistence
- `vm-boot-linux`: boot the bundled synthetic Linux `bzImage` + `initramfs` in a domU and run it to completion.
- `vm-linux-sh`: boot the interactive synthetic Linux guest, feed it a command script over COM1, and run it to halt.
- `vm-linux-real`: boot the upstream Linux `bzImage` + BusyBox `initramfs`, run a command script over COM1 to power-off.
- `vm-linux-live`: boot the real guest with a live serial console (host keystrokes go to COM1; `Ctrl-]` detaches).
- `vm-app`: boot the real guest with `app-hello.img` as `/dev/vda` and run `/app/run` (`hvos.app`), then destroy it.
- `vm-blk-rootfs-test`: boot the real guest on the 16 MiB ext4 `term-rootfs.img` (`virtio-blk`), `switch_root` into it, run `/sbin/init`, then destroy it.
- `vm-blk-write-test`: boot the real guest on a writable `term-rootfs.img`, remount `/` rw, write `/persist-marker.txt`, sync, read it back, check dirty sectors, then destroy it.
- `host-blk-sync-test`: boot the writable real guest (`vm-blk-write-test`), flush dirty 512-byte sectors to the host block disk (NVMe or `virtio-blk-pci`) via `Hc::HostBlkIo`, verify byte-for-byte, then destroy the guest.
- `host-nvme-probe`: probe the bare-metal PCIe NVMe / host block backend via `Hc::HostBlkIo`, write/flush/read-back/restore scratch LBAs `16..18`, and print `HVOS_HOST_NVME_OK`.
- `vm-blk-persist-test`: boot `dom1` on persistent disk slot 0 (16 MiB ext4), write a token, destroy `dom1`, boot `dom2` on the same slot, verify the token survived, then destroy and free the slot.

### Alpine Linux Guests
- `vm-alpine-boot-test`: boot a 192 MiB Alpine domain on writable 64 MiB ext4 `alpine-rootfs.img` (slot 0), verify `/etc/os-release` (`ID=alpine`), `/sbin/apk --version`, and `/etc/resolv.conf`, write a marker, power off, destroy, and free the slot.
- `vm-alpine-dns-test`: boot a 192 MiB Alpine domain on slot 0 with SLIRP uplink, lease via `udhcpc` (`nameserver 10.0.2.3`), run an active DNS query against `10.0.2.3`, then destroy and free the slot.
- `vm-alpine-apk-test`: boot a 192 MiB Alpine domain on slot 0 with SLIRP uplink, run `apk update && apk add --allow-untrusted hvos-hello` from `10.0.2.100`, run `/usr/bin/hvos-hello`, reboot a second domain onto slot 0 to verify persistence, then destroy and free the slot.
- `vm-alpine-clock-test`: boot a 192 MiB Alpine domain on slot 0 (128 MiB ext4), verify `/etc/ssl/certs/ca-certificates.crt` is non-empty and `date +%Y >= 2026` (synced from host UTC via `hvos_epoch=`), print `HVOS_ALPINE_CLOCK_OK`, and free the slot.
- `vm-alpine-https-test`: boot a 192 MiB Alpine domain on slot 0 with SLIRP uplink, lease via `udhcpc`, and verify TLS 1.3 against `https://dl-cdn.alpinelinux.org/alpine/v3.21/main/x86_64/APKINDEX.tar.gz` (prints `HVOS_ALPINE_HTTPS_OK` or `HVOS_ALPINE_HTTPS_SKIP_OFFLINE`), then free the slot.
- `vm-alpine-upstream-apk-test`: boot a 192 MiB Alpine domain on slot 0 with SLIRP uplink, install `curl`, `htop`, `tmux` from upstream HTTPS (or `hvos-hello` from `10.0.2.100` when offline), reboot a second domain onto slot 0 to verify persistence, print `HVOS_ALPINE_UPSTREAM_APK_OK` (or `_OFFLINE_OK`), and free the slot.
- `vm-alpine-desktop [--gui | --term] [--font-scale 1|2] [--self-test | --workstation-test | --smp-test | --qubes-test]`: by default (no flags) launches the live Xorg/Openbox GUI workstation when host NVMe + read-only `gui-rootfs.ext4` are attached — `Tab 1 [GUI]` (`256 MiB`, Openbox, NVMe slot 0) + `Tab 2 [VAULT]` (`64 MiB`, air-gapped, NVMe slot 1) with `Ctrl+Shift+D` for `fbDOOM`, `Ctrl+1..3` tab switching, `Ctrl+Shift+C/V` clipboard, and `Ctrl+Shift+Q` detach (`vm-attach` resumes, `Ctrl+Shift+E` tears down); `--term` selects the legacy 2-pane `HVOS-TERM` developer split; `--self-test`/`--workstation-test`/`--smp-test`/`--qubes-test` run the automated KVM gates. The two-pane split uses `domA` `10.0.2.15` slot 0 and `domB` `10.0.2.16` slot 1 with `1:1` native-aspect scanouts, `NetSwitch` + SLIRP uplink, and 128 MiB ext4 disks; `--workstation-test` verifies dual `600x700` HiDPI `hvos-fbterm` panes; `--smp-test` under `-m 512M` runs two panes concurrently on `-smp 4` APs with NVMe persistence (`HVOS_ALPINE_SMP_OK`), and under `-m 1536M` (or `--gui-smp-test`) boots `Tab 1 [GUI]` (`2 vCPUs`, `256 MiB`, Openbox, NVMe slot 0) + `Tab 2 [VAULT]` (`1 vCPU`, `64 MiB`, air-gapped, NVMe slot 1) + `Tab 3 [DISP]` (`1 vCPU`, `fbDOOM`) concurrently verifying `nproc == 2`, air-gap, `fbDOOM` input, `Ctrl+W`, and NVMe flush (`HVOS_GUI_SMP_WORKSTATION_OK`); `--qubes-test` enforces `WORK` vs air-gapped `VAULT` trust zones, `dom0`-mediated clipboard + policy-gated `vm-copy`, and NVMe persistence on `-smp 4` (`HVOS_ALPINE_QUBES_OK`).

### Graphics, Compositor & Framebuffer Terminals
- `win-layout <full|tile>`: set viewport placement for the next graphical guest (`tile` places at `(40, 60, 580, 680)` with a blue trust border).
- `win-focus <dom_id|none>`: give `virtio-input` focus to a domain (`none` clears focus).
- `win-bar`: draw the compositor top status bar (rows `0..36`) and verify rows `>= 44` are untouched.
- `win-cursor-test`: draw the status bar, move the cursor sprite over it and the desktop, hide it, and verify exact framebuffer restoration.
- `vm-gfx`: boot the real guest with `app-gfx.img` as `/dev/vda` and run the graphical `/app/run` (`virtio-gpu` + `virtio-input`), then destroy it.
- `vm-gfx-dual`: boot two graphical guests (`domA` left, `domB` right) concurrently, composite both panes, then destroy both.
- `vm-app-gui`: run `app-gfx.img` (left, blue border) and `app-gfx-alt.img` (right, green border) side by side, switch highlighted focus, then destroy both.
- `vm-desktop`: interactive desktop with status bar, `app-gfx` + `app-gfx-alt`, live host PS/2 polling, `F1`/`F2` and click focus switches.
- `vm-desktop-live [--ticks N | --self-test]`: persistent live desktop with status bar, cursor sprite, auto-respawning panes, and live keyboard/mouse until `Ctrl+Alt+Q` (or `N` iterations with `--ticks`).
- `vm-term-desktop [--self-test | --persist | --persist-test | --hidpi-test] [--font-scale 1|2]`: two interactive `term-rootfs.img` `hvos-fbterm` shells side by side with `1:1` scanouts, focus hotkeys, auto-respawn, and optional persistent disk slots `0`/`1`.
- `vm-fbterm-render-test`: boot `term-rootfs.img` in a tiled viewport, let `/bin/hvos-fbterm` render its banner and prompt via DRM dumb buffers, check flushed pixels, then destroy it.
- `vm-scanout-resize-test`: set a guest's `virtio-gpu` scanout to `600x700` (`Hc::DomGpuMode`), verify `fb0` reports `600,700`, flush into a `1:1` `(20, 48, 600, 700)` viewport, then destroy it.
- `vm-fbterm-hidpi-test`: boot a `600x700` scanout guest with `hvos_font_scale=2` (`16x32` glyphs, `37x21` cells), run `echo HVOS_SHELL_EXEC_OK` + `exit` via `HidBridge`, then destroy it.
- `vm-fbterm-shell-test`: boot `term-rootfs.img` with interactive `/bin/hvos-fbterm`, run `echo HVOS_SHELL_EXEC_OK` + `exit` via `HidBridge`, check blitted pixels, then destroy it.
- `vm-focus-test`: boot `domA` and `domB`, route synthetic keys only to the focused domain, switch focus, then destroy both.
- `vm-ptr-test`: boot a tiled graphical guest, click inside its viewport via `DomSendInput`, and verify `EV_ABS` + `BTN_LEFT` delivery.
- `vm-keymap-test`: boot a tiled graphical guest, inject `Shift+H,V,O,S`, `Left`, and `Enter` Set-1 scancodes via `HidBridge`, and verify full QWERTY keymap delivery.
- `vm-hid-test`: boot `domA` and `domB`, feed PS/2 scancodes and a mouse click through `HidBridge`, and check focus switches and per-domain event counts.

### Networking & SLIRP Uplink
- `host-net-probe`: read the host uplink `virtio-net` MAC via `Hc::HostNetIo`, send an ARP who-has for the SLIRP gateway, and wait for the reply.
- `vm-net-probe`: boot the real guest with `virtio-net` `eth0`, drain its raw TX frame and inject an RX frame via `Hc::DomNetIo`, then destroy it.
- `vm-net-ping`: boot `term-rootfs`, serve DHCP/ARP/ICMP echo (`10.0.2.2`) through `NetGateway` over `Hc::DomNetIo`, then destroy it.
- `vm-net-http`: boot `term-rootfs`, serve DHCP/ARP and HTTP on `10.0.2.2:8080` through `NetGateway` while BusyBox `wget` fetches it, then destroy it.
- `vm-uplink-ping`: boot `term-rootfs` on `NetSwitch` with SLIRP uplink enabled, lease via DHCP, and ping `10.0.2.2` via proxy ARP + L2 MAC-NAT over `Hc::HostNetIo`.
- `vm-uplink-http`: boot `term-rootfs` on `NetSwitch` with SLIRP uplink enabled, lease via DHCP, and `wget http://10.0.2.100/` (`guestfwd` to the `xtask` responder).
- `vm-net-desktop [--self-test | --uplink-test | --persist] [--font-scale 1|2]`: two networked `term-rootfs.img` containers on `NetSwitch` + `NetGateway`; `--self-test` verifies DHCP and `domA` fetching `INTERVM_PONG` from `domB:9000`.

### VirtIO-Sound Audio
- `vm-snd-probe-test`: spawn a Linux domain with `SND_ATTACH` (`virtio-snd` at `00:08.0`, `1AF4:1019`), verify Linux probes `virtio_snd` and creates `/dev/snd/pcmC0D0p` (`HVOS_VIRTIO_SND_PROBE_OK`), and tear down with zero leaked frames (`HVOS_VIRTIO_SND_HOST_OK`).
- `vm-snd-pcm-test`: spawn a Linux domain with `SND_ATTACH`, stream ~0.25s of a 440 Hz 48 kHz `S16_LE` stereo sine wave into `/dev/snd/pcmC0D0p` via ALSA `SNDRV_PCM_IOCTL_*`, verify `VirtioSnd` TX ring metrics (`tx_frames > 0`, `nonzero_samples > 0`) and `SND_DRAIN` (`HVOS_VIRTIO_SND_PCM_OK`), and tear down with zero leaked frames.
- `vm-snd-alsa-test`: boot a focused `[GUI]` domain (`SND_ATTACH` + `DISK_ATTACH_GUI_RO`, `aplay -l` + 48 kHz WAV playback) alongside an unfocused `[VAULT]` domain (`SND_ATTACH`), pump `host_audio_pump` (`SND_PUMP`) through host AC97 DMA, verify focused playback and muted background tab (`HVOS_VIRTIO_SND_ALSA_OK`), and tear down with zero leaked frames.
- `vm-audio-test`: boot `[DISP]` running real `fbDOOM` (`freedoom1.wad`) with `SND_ATTACH` + `DISK_ATTACH_GUI_RO`, verify `HVOS_REAL_DOOM_AUDIO_ENABLED`, inject `Enter` + `Ctrl` (fire weapon) via `HidBridge`, verify non-zero PCM audio frames reach host AC97 DMA (`HVOS_DOOM_AUDIO_OK`), close via `Ctrl+W`, and verify zero leaked frames.
- `vm-audio-tabs-test` (card 45.1): desktop audio routing across tabs in one KVM session (`HVOS_GUI_TEMPLATE=xfce` + `HVOS_SLIRP_EXT=1`, `-smp 4 -m 1536M`). Boots `[1: GUI]` (`alpine-xfce` live desktop, `hvos_gui=xfce hvos_gui_live=1`, `SND_ATTACH`) and drives it with `SND_PUMP` so the guest's ALSA probe (`aplay -D default /tmp/tone.wav` through `/etc/asound.conf` -> `/dev/snd/pcmC0D0p`, `HVOS_DESKTOP_AUDIO_GUEST_OK`) reaches host AC97 (`HostAudioStats.focused_bytes > 0`, `SndStats.total_tx_frames > 0`). Then opens `[2: VAULT]` (continuous `/bin/hvos-snd-test --loop` PCM stream, `SND_ATTACH`) and `[3: DISP*]` (live `fbDOOM`, `HVOS_DOOM_ALSA_ROUTE_OK`), switches focus with `Ctrl+1..3` through `HidBridge` while timing `SND_PUMP` + layout (non-blocking, zero underrun hangs), verifies the focused tab routes to host AC97 while the background tab's PCM is discarded (`muted_bg_bytes` grows, no leak), exercises global mute/unmute via `Hc::DomSetDisk(AUDIO_MIX_OP = 16)` (`AUDIO_MIX_OP_SET_MUTE` / `AUDIO_MIX_OP_TOGGLE_MUTE`, `frames_played` frozen while muted and resuming after unmute; `AudioMixerStats` reports `focused_dom`/`muted`/`active_tabs`/`stream_active`/`frames_played`/`muted_bytes`), tears down with `mem: free=` before == after and zero `TRACE_FAULT`, and prints `HVOS_AUDIO_TABS_OK`.
- `vm-topbar-test` (card 45.2): interactive `dom0` top-bar status badges & compartment controls (`NET`/`FW`/`VPN`/`USB`/`CRYPT`/`SND`) in one KVM session (`HVOS_GUI_TEMPLATE=debian`). Renders initial top-bar badges (`HVOS_TOPBAR_STATE_OK`), then drives both hotkeys and clickable top-bar hitboxes (`hit_test_topbar`): `Ctrl+Shift+N` / `Ctrl+Shift+P` / `VPN` click (`vpn-up`/`vpn-down`, audited `vpn-up`/`vpn-down`), `Ctrl+Shift+M` / `SND` click (`SND:MUTE`/`SND:ON`), `Ctrl+Shift+U` / `USB` click (denies `[DISP*]` with `usb-deny`, attaches to `[WORK]` with `usb-attach`, detaches with `usb-detach`), and `Ctrl+Shift+B` / `[+ DEB]` click (spawns an interactive `debian-13` `glibc` shell AppVM tab, `HVOS_DEBIAN_GLIBC_OK` + `HVOS_DEBIAN_SHELL_READY`), then tears down with `mem: free=` before == after and zero `TRACE_FAULT` (`HVOS_TOPBAR_CTRL_OK`).
- `vm-wg-debian-test` (card 45.3): real WireGuard UDP peer egress + `debian-13` (`glibc`) persistent `apt`/`dpkg` workflow over encrypted `persist0` in one KVM session (`HVOS_GUI_TEMPLATE=debian HVOS_SLIRP_EXT=1`, `-smp 4 -m 1536M`). Starts `sys-net` + DHCP (discovering the live host `UdpTunnelTerminator` port via SLIRP `bootfile=wg:<port>`) and `sys-firewall`, encrypts and unlocks `persist0` slot-0 slices (`ChaCha20-Poly1305`), boots `debian-13` with `vpn-down` (verifying egress fails closed with `HVOS_WG_KILLSWITCH_GUEST_OK leaked=0`, `leak_tx=0` on `sys-net`, and `vpn-deny` logged in `sec-audit`, while persisting `/home/debian-wg-user.txt` + `/var/cache/apt/archives` + `dpkg` status, `HVOS_DEBIAN_WRITE_OK`), exercises `crypt-lock` (zeroize + raw ciphertext leak scan) -> `crypt-unlock` -> `vpn-up` (configured UDP peer endpoint `203.0.113.2:<port>`), restarts `debian-13` to verify persisted `/home` + `dpkg` + `apt` cache + `glibc` (`HVOS_DEBIAN_PERSIST_OK`) and round-trip authenticated ChaCha20-Poly1305 WireGuard UDP peer datagrams over `sys-vpn -> sys-firewall -> sys-net -> SLIRP -> host UdpTunnelTerminator` (`HVOS_WG_PEER_OK`), and tears down cleanly with `HVOS_WG_DEBIAN_OK`, `mem: free=` before == after, and zero `TRACE_FAULT` (`kind=7`).
- `vm-fbdoom-soak-test`: boot `[DISP]` running real `fbDOOM` (`freedoom1.wad`) with `SND_ATTACH` + `DISK_ATTACH_GUI_RO`, inject sustained movement/fire inputs for ~25s while pumping `SND_PUMP` into host AC97, verify fbDOOM stays alive (`HVOS_FBDOOM_SOAK_OK`) with non-zero drained PCM samples, and tear down with zero leaked frames (`nvme_flushes=0`).
- `snapshot-abi-test` (card 38.0): exercise the `Hc::DomSnapshotOp = 49` ABI smoke path — create a flat 1 MiB domain, `SnapQuiesce`/`SnapResume` pause-state toggling, `SnapDirtyArm`/`SnapDirtySync` (implemented in card 38.2), plus `-EINVAL` for an unknown opcode, with zero leaked frames (`HVOS_SNAPSHOT_ABI_OK`).
- `pkg-abi-test` (card 39.0): exercise the `Hc::DomPkgOp = 50` `hvpkg` ABI smoke path — register a valid `HVPKG01` manifest (`Register`), read it back (`Query`), re-verify the digest (`Verify`), audit the registry counters (`Audit`), reject a bad magic and a tampered payload (`-EINVAL`) and a disallowed trust zone (`-EPERM`), `Remove` the entry, and prove `dom_destroy` drops it, with zero leaked frames (`HVOS_PKG_ABI_OK`).
- `template-abi-test` (card 41.0): exercise the `Hc::DomTemplateOp = 51` TemplateVM/CoW ABI — spawn two `[WORK]` and one `[DISP]` 1 MiB flat domain, `Bind` a `CowPersist` overlay (`persist0` LBAs `43000..45048` CoW + `45048..49144` `/home`) to `[WORK]`, `Query` it back, reject a duplicate persistent slice on the second `[WORK]` domain (`-EBUSY`) and a persistent slice on `[DISP]` (`-EPERM`), reject persistent LBAs on a volatile overlay (`-EINVAL`), `Bind` `CowVolatile` on `[DISP]`, bump the generation twice with `ResetCow` (`-> 2`), `Unbind`, and prove `DomDestroy` drops the bindings with zero leaked frames (`HVOS_TEMPLATE_ABI_OK`).
- `vm-cow-overlay-test` (card 41.1): TemplateVM copy-on-write overlay + per-zone persistent `/home` — boot a `[WORK]` domain (`CowPersist`, `persist0` LBAs `43000..47096` CoW + `47096..55288` `/home`, pre-formatted ext4 by `xtask`) and stamp `/home/work-secret.txt` + `/etc/cow-marker` into the overlay upperdir/`/home` slice, boot a `[DISP]` domain (`CowVolatile`, tmpfs upperdir + tmpfs `/home`, zero `persist0` writeback) and stamp ephemeral markers, then respawn a fresh `[WORK]` on the same slices and verify both markers survived (`HVOS_COW_PERSIST_OK`), with `mem: free=` before == after (`HVOS_COW_OVERLAY_OK`).
- `vm-template list` (card 41.2 / 44.0): print the built-in OS template catalog (`alpine-gui`, `alpine-base`, `alpine-xfce` id=3 since card 42.2, `debian-13(id=4,glibc)` since card 44.0) and, via `Hc::DomTemplateOp` `Query`/`Stats`, every live bound child AppVM — `dom`, trust `zone`, `template`, overlay `mode` (`cow-persist`/`cow-volatile`/`read-only`), `cow_lba`, `home_lba`, `cow_gen` — plus the binding count.
- `vm-template info <name>` (card 44.0): print a built-in template's `id`, `family` (`alpine`/`debian`), `libc` (`musl`/`glibc`), the read-only rootfs it attaches, and its `overlayfs` + `persist0` `/home` slice layout (`vm-template: info name=debian-13 id=4 family=debian libc=glibc rootfs="…" cow_overlay=overlayfs home_slice=persist0`).
- `vm-template clone <alpine-gui|alpine-base|alpine-xfce|debian-13> <work|disp> [--slot <0|1>]` (card 41.2 / 42.2 / 44.0): spawn a template AppVM and bind it through `Hc::DomTemplateOp` `Bind`. `work` = `CowPersist` on `persist0` slot 0 (CoW `43000..47096` + `/home` `47096..55288`, `DISK_ATTACH_COW_SLICE`/`DISK_ATTACH_HOME_SLICE` attached, zone-appropriate `DomSetCaps`); `disp` = `CowVolatile` (tmpfs overlay, no persistent LBAs). `debian-13` AppVMs also get the read-only Debian rootfs image (`gui0`, attached under `HVOS_GUI_TEMPLATE=debian`) via `DISK_ATTACH_GUI_RO` (`hvos_tpl=debian` overlay `lowerdir`) so `glibc` binaries run natively. Prints the new `dom_id`; `vm-run <id>` boots it. The first `work` clone of a slot captures a pristine copy of the CoW slice into the reserved `persist0` backup region (`55288` magic + `55289..59385`).
- `vm-app-create <name> <template>` (card 44.0): create a persistent `[WORK]` AppVM named `<name>` backed by `<template>` (e.g. `vm-app-create work-deb debian-13`) on `persist0` slot 0 — same `Bind` + `DISK_ATTACH_COW_SLICE`/`HOME_SLICE` attachment as `vm-template clone <template> work`, with the domain name set to `<name>` and the read-only template rootfs as the overlayfs `lowerdir`.
- `vm-template reset-cow <dom_id>` (card 41.2): for a `CowPersist` (`[WORK]`/`[VAULT]`) AppVM, restore the pristine CoW upperdir/`workdir` slice from the backup and bump `cow_generations` via `Hc::DomTemplateOp` `ResetCow`. The separate `/home` slice is never touched, so `/home` data survives a root-delta reset. `[DISP]`/unbound domains and slots without a captured backup are rejected.
- `vm-template-test` (card 41.2): `list` → `clone alpine-gui work` (`CowPersist`) writing `/home/keep-me.txt` + `/etc/wipe-me.txt` → verify `list` shows the child at `cow_gen=0` → `reset-cow` (`cow_gen=1`, pristine CoW restored, `/home` untouched) → respawn on the same slot (`/home/keep-me.txt` present, `/etc/wipe-me.txt` gone) → tear down with `mem: free=` before == after (`HVOS_VM_TEMPLATE_OK`, zero `TRACE_FAULT`).
- `vm-debian-template-test` (card 44.0): end-to-end proof of the `debian-13` (`trixie`) `glibc` template — `vm-template list` / `info debian-13` → clone `[WORK] debian-13` (`CowPersist`, persist0 slot 0) → boot the Debian rootfs via overlayfs (writable CoW upper layer + persistent `/home` slice), guest asserts `current_clocksource == tsc`, runs the dynamically-linked `/usr/local/bin/hvos-glibc-probe` (`HVOS_DEBIAN_GLIBC_OK`), writes `/home/debian-keep.txt` + `/etc/debian-wipe.txt` (`HVOS_DEBIAN_PHASE_WRITE_OK`) → `vm-template reset-cow` discards the rootfs CoW delta (`cow_gen 0->1`, `/home` untouched) → respawn verifies `/home/debian-keep.txt` survived and `/etc/debian-wipe.txt` is gone (`HVOS_DEBIAN_PHASE_CHECK_OK`) → tear down with `mem: free=` before == after and zero `TRACE_FAULT` (`HVOS_DEBIAN_TEMPLATE_OK`).
- Batch 41 end-to-end gate (card 41.3): `bash scripts/gate-41.3.sh` runs the whole TemplateVM CoW-overlay lifecycle in a **single** KVM q35 `-smp 4` session — `template-abi-test` → `vm-cow-overlay-test` → `vm-template-test` — asserting `HVOS_TEMPLATE_ABI_OK`, `HVOS_COW_OVERLAY_OK` and `HVOS_VM_TEMPLATE_OK` with `mem: free=` before == after and zero `TRACE_FAULT` (the `v3.2.0` closeout gate).
- `help [--tests|all]` (card 42.0): bare `help` prints four operator groups (`Desktop & Tabs`, `Templates & Snapshots`, `Packages & Security`, `System & Diagnostics`) and hides the `*-test`/`*-probe`/`*-bench` suites; `help --tests` / `help all` lists the full verification catalogue.
- Detach / re-attach / shutdown keys (card 42.0): inside a live desktop session `Ctrl+Shift+Q` detaches back to `dom0>` without destroying the domains (they keep running, inspect them with `vm-template list` / `hvpkg list`), `dom0> vm-attach [--ticks N]` resumes the compositor, and `Ctrl+Shift+E` (or `Ctrl+Alt+Q`, `dom0> vm-session-stop`) tears the whole session down.
- Batch 42 end-to-end gate (card 42.3): `bash scripts/gate-42.3.sh` runs the whole Batch 42 lifecycle in a **single** KVM q35 `-smp 4 -m 1536M` session with `HVOS_GUI_TEMPLATE=xfce` and a 280 MiB NVMe disk — `desktop-detach-test` → `gpu-dirty-rect-test` → `xfce-desktop-test` — asserting `HVOS_DESKTOP_DETACH_OK`, `HVOS_GPU_DIRTY_RECT_OK`, `HVOS_REAL_XFCE_SESSION_OK` and `HVOS_XFCE_DESKTOP_OK` with `mem: free=` before == after and zero `TRACE_FAULT` (the `v3.3.0` closeout gate).
- Batch 43 end-to-end gate (card 43.3): `bash scripts/gate-43.3.sh` runs the whole Batch 43 stack in a **single** KVM q35 `-smp 4 -m 1536M` session (`HVOS_GUI_TEMPLATE=xfce` + `HVOS_SLIRP_EXT=1`) — `xfce-desktop-test` + `vm-xfce-desktop` detach/resume/idle-trace + `vm-session-stop`, `fw-rule` CLI + `sys-firewall-test`, `sys-vpn-test` kill-switch + `vpn-up`/`vpn-down` lifecycle — asserting TSC clocksource, idle CPU 0 trace delta, `fw-deny`/`vpn-deny` audits, `mem: free=` before == after, and zero `TRACE_FAULT` (the `v3.4.0` closeout gate).
- `hvpkg search` (card 39.1/40.2): list the built-in `HVPKG01` catalog (`name`, `version`, `allowed_zones`, `format`, `sha256` prefix) — the three fixed fixtures plus the four curated daily-driver bundles `htop`/`curl`/`nano`/`tmux` — mirroring the `/pkg/index` the xtask `HttpResponder` (`10.0.2.100`) serves.
- `hvpkg list [dom_id]` (card 39.1): report the hypervisor package registry counters + live domains (no argument) or the installed packages of `<dom_id>` (querying each catalog name via `Hc::DomPkgOp` `Query`).
- `hvpkg install [--offline] <dom_id> <pkg>` (card 39.1/39.2/40.2): validate the `HVPKG01` manifest (magic, `allowed_zones_mask` trust-zone ACL, SHA-256 digest) *before* touching the guest, capture an automatic pre-install `HVSNAP01` snapshot (`pre-hvpkg-<dom_id>-<pkg>`), register the manifest via `Hc::DomPkgOp` `Register`, and stage the verified payload into `<dom_id>` via the File Diode (`Hc::DomFileDiodeOp`). With `--offline`, the bundle is read and re-verified from the `persist0` package cache — the extended multi-chunk cache (LBAs `40100..42148`), falling back to the small `40000..40008` cache (`-ENOENT` when not cached). `hvpkg-broken` and zone violations are rejected with zero state mutation. A stale or already-destroyed `<dom_id>` is rejected up front with `error: hvpkg: domain d<N> is not running` (instead of a confusing `SnapQuiesce failed`).
- `hvpkg cache [<pkg>|--all]` (card 39.2/40.2): SHA-256-verify a bundle from the in-ROM catalog and persist a magic-headered `HVPKGCACHE02` directory + `HVPKG01` bundle record to the extended `persist0` cache (LBAs `40100..42148` = 1 MiB of multi-chunk bundle storage, clear of the `vm-save`/`vm-restore` snapshot store and the small `HVPKGCACHE01` cache at `40000..40008`). `--all` caches every valid catalog bundle (the fixtures + the four daily-drivers; `hvpkg-broken` is skipped because it never validates).
- `hvpkg promote <src_disp_dom> <dst_work_dom> <pkg>` (card 39.2): Qubes-style cross-zone sandbox promotion — the source must be a `[DISP]` (`TrustZone::Disposable`) domain with `<pkg>` actively registered (`DomPkgOp` `Query`), and the destination must be `[WORK]` with `<pkg>` allowed in `PkgHeader.allowed_zones_mask`. On success it captures a pre-install `HVSNAP01` checkpoint, stages the payload via the File Diode, and `DomPkgOp` `Register`s the manifest on the destination. Promoting into `[VAULT]` or a `DISP`-only package is rejected with `-EPERM` before touching the target domain.
- `hvpkg rollback <dom_id> <pkg>` (card 39.1): restore the `pre-hvpkg-<dom_id>-<pkg>` `HVSNAP01` checkpoint via `SnapRestore` (a fresh domain) and remove the package registry entry (`Hc::DomPkgOp` `Remove`). Like `install`, a domain that is no longer running is rejected first with `error: hvpkg: domain d<N> is not running`.
- `hvpkg-demo`: one-command walkthrough of the whole offline `hvpkg` workflow on the live desktop — `hvpkg cache htop` into the extended `persist0` bundle cache, spawn a `[DISP]` and a `[WORK]` domain, `hvpkg install --offline <disp> htop`, `hvpkg promote <disp> <work> htop`, print `hvpkg list` for both domains, then destroy the demo domains and assert `mem: free=` before == after (`HVOS_HVPKG_DEMO_OK`). Use it to see a real bundle move from an untrusted sandbox into a `[WORK]` AppVM without typing the individual commands.
- `hvpkg-install-test` (card 39.1): end-to-end `hvpkg` lifecycle — spawn a flat test domain, reject `hvpkg-broken` (tampered digest, zero mutation), install `hvpkg-hello` (automatic pre-install snapshot + SHA-256 verify + File Diode payload stage), list it, roll it back to pre-install state, destroy the domain, and assert `mem: free=` before == after (`HVOS_HVPKG_INSTALL_OK`).
- `hvpkg-sandbox-test` (card 39.2): offline `persist0` bundle cache + cross-zone sandbox promotion — `hvpkg cache hvpkg-hello` then `hvpkg install --offline` (installs from `persist0`), spawn `[DISP]`/`[WORK]`/`[VAULT]` test domains, `hvpkg install <disp> hvpkg-hello`, `hvpkg promote <disp> <work> hvpkg-hello` (succeeds), `hvpkg promote <disp> <vault> hvpkg-hello` (`-EPERM`, zero mutation on `[VAULT]`), clean up all test domains, and assert `mem: free=` before == after (`HVOS_HVPKG_SANDBOX_OK`).
- `hvpkg-pack-test` (card 40.0): multi-chunk `HVPKG01` (`PKG_FMT_TAR_GZ`) bundle pack + stream — build a deterministic 128 KiB tar.gz-tagged bundle in dom0 RAM, register it (`DomPkgOp` `Register`), stream its payload through the File Diode in sequential 4 KiB chunks with whole-bundle SHA-256 verification, persist it to the extended `persist0` cache (LBAs `40100..42148`), reload + re-verify, confirm via `DomPkgOp` `Audit`, and tear down with zero leaked frames (`HVOS_HVPKG_PACK_OK`).
- `hvpkg-real-app-test` (card 40.1): end-to-end real application delivery — boot `[DISP]` + `[WORK]` Alpine guests running `/sbin/hvpkg-agent`, deliver the `hvpkg-probe` `.tar.gz` bundle (`PKG_FMT_TAR_GZ` + `PKG_FLAG_RUN_HOOK`) over the chunked vsock diode inbox, verify `/usr/local/bin/hvpkg-probe` executes inside both, confirm `[VAULT]` promotion is rejected `-EPERM`, and tear down cleanly (`HVOS_HVPKG_REAL_APP_OK`).
- `hvpkg-catalog-test` (card 40.2): end-to-end daily-driver catalog + offline-cache + real-guest delivery — verify `hvpkg search` discovers all four daily-driver bundles (`htop`/`curl`/`nano`/`tmux`), `hvpkg cache --all` persists every valid bundle to the extended `persist0` cache (LBAs `40100..42148`), load the cached `htop` bundle offline and deliver it (`hvpkg_real_deliver` over the vsock inbox) to a `[WORK]` Alpine guest running `/sbin/hvpkg-agent`, verify `/usr/local/bin/htop` executes inside the guest (`HVPKG_GUEST_INSTALLED htop` + `HVPKG_CATALOG_RUN_OK htop`), and tear down with zero leaked frames (`HVOS_HVPKG_CATALOG_OK`).
- `Ctrl+N` `[+ TAB]` launcher `[4] Disp` (card 39.3): when the read-only `gui-rootfs.ext4` is attached, `Ctrl+N` → `[4]` now opens a clean ephemeral Alpine/Openbox **`[DISP]` desktop** (`Xorg :0` + `Openbox` + `xterm` + `PCManFM`, `TrustZone::Disposable`), with zero `persist0`/NVMe writeback and clean `Ctrl+W` teardown returning focus to `Tab 1`. Without `gui-rootfs` it falls back to the legacy fbDOOM tab. Explicit `doom-tab` / `Ctrl+Shift+D` (and `fbdoom` test commands) still spawn `fbDOOM` directly and are unaffected.
- `vm-snapshot-test` (card 38.1): kernel VM checkpoint capture + SHA-256 verified restore — quiesce a flat `snap` counter-loop domain, capture an `HVSNAP01` snapshot into dom0 RAM, verify header magic/version and the post-header SHA-256 digest, destroy the original (frames return), reject a byte-flipped tampered copy (`-EINVAL`, zero leaks), restore a fresh domain and resume it from the exact checkpointed `RIP`, and tear down with zero leaked frames (`HVOS_VM_SNAPSHOT_OK`).
- `vm-save <dom_id> <name>` (card 38.2): quiesce `<dom_id>`, capture its `HVSNAP01` image via `SnapCapture`, SHA-256 verify it, and persist it to the host `persist0` disk for `vm-restore`.
- `vm-restore <name> [WORK|VAULT|DISP]` (card 38.2): fetch a persisted `HVSNAP01` snapshot by name, hydrate a fresh domain via `SnapRestore`, bind its trust zone, and resume it.
- `vm-snapshots` (card 38.2): list persisted snapshot names, byte sizes, and SHA-256 prefixes from the host snapshot store.
- `vm-migrate-test` (card 38.2): dirty-page incremental live migration — capture a base checkpoint, arm `SnapDirtyArm`, mutate a subset of pages, harvest the dirty bitmap via `SnapDirtySync` (`0 < dirty_pages < total_pages`), restore `dst` and prove byte-exact RAM + register continuity (`HVOS_VM_MIGRATION_OK`).
- `vm-torture-test`: spawn 4 concurrent tabs (`[GUI]`, `[VAULT]`, `[DISP]`, `[WORK]`) with active `virtio-gpu` scanouts and `SND_ATTACH`, execute 20 rapid focus cycles (`Ctrl+1..4`) while pumping `SND_PUMP` and injecting keyboard/pointer events, close and reopen `[DISP]` and `[WORK]` 5 times via `tab-close` / `tab-open`, inspect `hv-trace stats` for zero `TRACE_FAULT` entries, tear down all tabs cleanly, and verify `mem: free=` before == after (`HVOS_TORTURE_STRESS_OK`).
- `vm-theme-hud-test`: boot `[GUI]` (`2 vCPUs`, `Xorg`, `SND_ATTACH`, `CyberDruid` Openbox theme + root menu) alongside `[VAULT]` (`1 vCPU`, `Cli`), verify the `32px` Cyber-Druid compositor HUD (`vCPU`, free `RAM MiB`, `SND:ON` vs `SND:MUTE`, `HVOS_CYBER_DRUID_THEME_OK`, `HVOS_CYBER_DRUID_HUD_OK`, `px > 50_000`), and tear down all tabs with zero leaked frames.
- `vm-perf-bench`: run the dirty-rect `virtio-gpu` scanout microbenchmark (`blit_reduction_pct >= 50`), verify fast-path xAPIC EOI/TPR VMEXITs and invariant `RDTSC` passthrough, verify `HidBridge` + `FOCUS_SET` modifier release (`KEY_1` / `KEY_DOT` delivered unshifted after holding `Shift` across a tab switch: `HVOS_PERF_SHIFT_OK`, `HVOS_PERF_OPT_OK`), and tear down with zero leaked frames.
- `vm-qol-test`: verify the centered Cyber-Druid `[+ TAB]` launcher overlay (`Ctrl+N` -> `[4] Disp (Openbox Desktop)` -> `Ctrl+W`, plus `Ctrl+N` -> `Esc`), `Ctrl+Shift+V` policy-gated clipboard paste (`[sec-audit]` allow on `[GUI]` / deny on `[VAULT]`), and `/home/persist.txt` NVMe slot 0 persistence across `[GUI]` tab restart (`HVOS_WORKSTATION_QOL_OK`), tearing down with zero leaked frames.
- `vm-alpine-desktop --showcase-test`: end-to-end Cyber-Druid workstation showcase (`-smp 4 -m 1536M` + 280 MiB NVMe): boots `Tab 1 [GUI]` (`2 vCPUs`, `256 MiB`, `Xorg`, `CyberDruid` theme, `SND_ATTACH`, persistent `/home` on NVMe slot 0) + `Tab 2 [VAULT]` (`1 vCPU`, `64 MiB`, air-gapped, NVMe slot 1), verifies the `32px` telemetry HUD, launches `Tab 3 [DISP]` (`fbDOOM` + live AC97 audio) via `Ctrl+N` `[+ TAB]` overlay -> `[4]`, verifies `Ctrl+Shift+V` clipboard allow/deny (`[sec-audit]`), closes `[DISP]` via `Ctrl+W` (zero NVMe flush), flushes both persistent slots (`nvme_flushed >= 2`), and tears down with `HVOS_SHOWCASE_WORKSTATION_OK` and zero leaked frames.

### Bootable USB Image & Bare-Metal NVMe Safeguard (Batch 35)
- `cargo xtask build-usb [--with-gui-rootfs | --gui-rootfs <path>] [--out <path>] [--skip-build]`: builds `target/hvos-usb.img`, a hybrid GPT UEFI (`EF00` FAT32 ESP with `\EFI\BOOT\BOOTX64.EFI`, `limine.conf` `timeout: 2`, `hvos-kernel`, and `dom0.elf`) + legacy BIOS (`EF02` BIOS Boot Partition populated via `limine bios-install`) raw disk image ready for `dd` / Rufus or QEMU OVMF.
- `nvme-format-hvos --confirm | --unsafe-nvme`: writes the 512-byte `HVOSNVME` signature header to physical NVMe LBA 0 and unlocks writes (`safe_ro=0`), or unlocks writes without formatting via `--unsafe-nvme`. Refuses without an explicit flag.
- `vm-nvme-safeguard-test`: verifies that an unformatted physical NVMe namespace is mounted `safe_ro=1` and rejects writes with `-EPERM` (`HVOS_NVME_SAFEGUARD_BLOCKED` / `HVOS_NVME_SAFEGUARD_OK`), formats LBA 0 with `HVOSNVME`, verifies subsequent writes/flushes/read-backs succeed (`HVOS_NVME_SAFEGUARD_TEST_OK`), and leaves zero leaked frames.
- `vm-q35-boot-test`: verifies ACPI RSDP/MADT/MCFG/HPET discovery, calibrated `tsc_khz` (`[500_000..=10_000_000]` kHz), host PCIe ECAM/CF8 bus scan, and `dom0>` post-GUI PS/2 modifier reset + AUX mouse byte discarding (`HVOS_Q35_ACPI_TSC_OK`) with zero leaked frames.
- `hw-report`: prints a structured bare-metal hardware readiness report covering CPU vendor/brand, `SVM`/`NPT`/`NRIPS`/`AVIC`/`Invariant TSC` flags, calibrated `tsc_khz` + source, free/total physical RAM (`MiB`), ACPI/PCIe ECAM (`MCFG` + bridge VID:DID + device count), detected NVMe controller (`BDF`, `VID:DID`, sectors, `safe_ro`/`hvos_magic`), and detected NIC (`BDF`, `VID:DID`, driver, MAC, link status), ending with `HVOS_HW_REPORT_OK`.
- `hv-trace [dump|clear|stats]` — Inspect or clear the lock-free per-CPU kernel flight-recorder ring buffer (`HVOS_TRACE_OK`).

### At-Rest Storage Encryption (`persist0`)
- `crypt-format <passphrase>`: first-boot non-destructive initialization of ChaCha20-Poly1305 encryption in place on a fresh `persist0` volume (CoW + `/home` slot-0 slices); refuses to re-format if an `HVOSCRYPTV01` header is already present.
- `crypt-unlock <passphrase>`: derive the 256-bit volume key, verify the `HVOSCRYPTV01` header MACs, and unlock `persist0` slices.
- `crypt-lock`: zeroize the in-memory volume key and re-engage locked fail-closed mode.
- `crypt-status`: report lock state, cipher, active slices, and verified/failed sector counts.
