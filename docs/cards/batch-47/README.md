# Batch 47 — Practical Multicore v1

Static asymmetric core partitioning + per-device lock splitting. No dynamic vCPU migration or cross-core TLB shootdowns in this batch.

| Sub-Card | Focus | Primary Files | Exit Criteria |
| :--- | :--- | :--- | :--- |
| **47.1** | Split `dom.dev_lock` + drop `cli` around host-fb blits | `crates/kernel/src/virtio.rs`, `crates/kernel/src/domain.rs`, `crates/virtio-modern/src/gpu2d.rs` | Separate per-device locks (`gpu`, `net`, `blk`, `input`, `snd`); no cross-device stalls; `gate-45.4.sh` & `gate-45.0.sh` green |
| **47.2** | Static core pinning (asymmetric partitioning) | `crates/kernel/src/sched.rs`, `crates/dom0-rt/src/shell.rs`, `hvos-run` (`-smp`) | Core 0 = `dom0`/compositor/HID; Core 1 = `sys-net`/`sys-firewall`/`sys-vpn`; Cores 2+ = guest vCPUs (graceful fallback if `<4` cores); zero vCPU migration |
| **47.3** | Async service-domain pump + `gate-47.0.sh` | `crates/dom0-rt/src/shell.rs`, `scripts/gate-47.0.sh` | `dom0` compositor loop no longer blocks on `sys-net`/`sys-firewall` steps; new gate verifies concurrent GPU + net + multi-tab load with zero lockups and zero frame leaks |

## Shared Guardrails
- Start each sub-card from clean `HEAD` (`handoff-baseline`).
- Do **not** modify `.cargo/config.toml`, `Cargo.toml`, or `crates/dom0-rt/Cargo.toml`.
- Never hold two device locks simultaneously; if touching both domain and device state, strictly enforce `domain -> device` lock order.
- Run `cargo xtask iso --dom0-shell`, `gate-45.4.sh`, `gate-45.0.sh`, `gate-43.3.sh`, `cargo test`, `cargo fmt --all --check`, and `guard.sh --clean` before committing each card.
