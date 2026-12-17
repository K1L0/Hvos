# Card 47.2 — Static Core Pinning (Asymmetric Partitioning)

Start from `HEAD` (`handoff-baseline`) after Card 47.1 is committed.

## Scope & Guardrails
- Read **only** targeted slices around:
  - `crates/kernel/src/sched.rs` (AP dispatch, `run_to_end`, `run_ap_slice`, vCPU-to-pCPU assignment)
  - `crates/dom0-rt/src/shell.rs` (domain creation, `desktop_session_run`, `sys-net` / `sys-firewall` / `sys-vpn` stepping)
  - `hvos-run` (QEMU `-smp` topology)
- Do **not** modify `.cargo/config.toml`, `Cargo.toml`, or `crates/dom0-rt/Cargo.toml`.
- Do **not** implement dynamic vCPU migration or work-stealing runqueues.

## Deliverables
1. **Asymmetric Static Core Assignment:**
   - Pin roles statically to physical cores when `>= 4` CPUs are available:
     - **Core 0:** `dom0` compositor, `HidBridge` input polling, and top-bar/control handling.
     - **Core 1:** Service domains (`sys-net`, `sys-firewall`, `sys-vpn`).
     - **Cores 2+:** Guest vCPUs (`[1: GUI]`, `[2: WORK]`, `[3: DEBIAN]`) with zero vCPU migration across cores.
   - Implement a clean, deterministic fallback mapping when QEMU/host exposes `< 4` cores (e.g., 2-core or 1-core gate runs) so existing CI/gate scripts continue passing unchanged.
2. **QEMU Topology (`hvos-run`):**
   - Ensure `hvos-run` defaults to `-smp 4` (or respects an override env var like `HVOS_SMP`) so interactive sessions exercise the full 4-core layout.
3. **Verify & Commit:**
   - Rebuild: `cargo xtask iso --dom0-shell`
   - Run:
     - `bash scripts/gate-45.4.sh`
     - `bash scripts/gate-45.0.sh`
     - `bash scripts/gate-43.3.sh`
     - `cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask`
     - `cargo fmt --all --check`
     - `bash scripts/guard.sh --clean`
   - Commit cleanly as Batch 47.2 and update tag `handoff-baseline`.
