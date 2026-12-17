# Card 47.3 — Async Service-Domain Pump & `gate-47.0.sh`

Start from `HEAD` (`handoff-baseline`) after Card 47.2 is committed.

## Scope & Guardrails
- Read **only** targeted slices around:
  - `crates/dom0-rt/src/shell.rs` (`NetFabric::pump_sysnet`, `desktop_session_run`, `tick_dirty_rects`, `HidBridge::pump_host`)
  - Existing gate scripts (`scripts/gate-45.0.sh`, `scripts/gate-45.4.sh`) for harness conventions
- Do **not** modify `.cargo/config.toml`, `Cargo.toml`, or `crates/dom0-rt/Cargo.toml`.

## Deliverables
1. **Decouple `dom0` Compositor Loop from Service-Domain Steps:**
   - Move `sys-net` / `sys-firewall` (`+ sys-vpn`) stepping off Core 0's synchronous compositor tick so `desktop_session_run` exchanges frames via bounded, non-blocking ring operations without waiting on service-domain `Hc::DomUnpause` slices.
   - Keep `HidBridge` polling and `virtio-gpu` scanout flushes responsive under sustained network and disk bursts.
2. **Add `scripts/gate-47.0.sh`:**
   - Create a headless/QEMU regression gate verifying:
     - Multi-core boot (`-smp 4`) with expected static core assignments logged.
     - Concurrent GPU repaints + live/SLIRP network traffic + multi-tab (`[1: GUI]` + `[2: WORK]` / `[+ DEB]`) activity with zero lockups.
     - Clean teardown (`vm-session-stop`) with `mem` free-frame count returning to baseline (zero frame leaks).
3. **Verify & Commit:**
   - Rebuild: `cargo xtask iso --dom0-shell`
   - Run:
     - `bash scripts/gate-47.0.sh`
     - `bash scripts/gate-45.4.sh`
     - `bash scripts/gate-45.0.sh`
     - `bash scripts/gate-43.3.sh`
     - `cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask`
     - `cargo fmt --all --check`
     - `bash scripts/guard.sh --clean`
   - Commit cleanly as Batch 47.3 and update tag `handoff-baseline`.

4. **Update `BOOK.md` (Documentation Sync):**
   - Update the Preface version/summary so it reflects the current release and includes Batches 44–47.
   - Update Chapter 3's `dom0 GPA Map` staging buffers from `0x0180_0000` to `0x0191_0000`.
   - Verify Chapter 31.3's `VpnToggle` hotkey (`Ctrl+Shift+N` vs `Ctrl+Shift+P`) matches `crates/virtio-modern/src/input.rs` and `docs/USAGE.md`.
   - Append concise chapters/sections covering Batch 46 (Daily-Driver Finish) and Batch 47 (Practical Multicore v1: per-device lock split, static core pinning, async service-domain pump, and `gate-47.0.sh`).
