# Card 47.1 — Per-Device Lock Split & Interrupt-Safe Host-FB Blits

Start from `HEAD` (`handoff-baseline`) after Batch 46 is committed.

## Scope & Guardrails
- Read **only** targeted slices around:
  - `dom.dev_lock` definition and all lock acquisition sites in `crates/kernel/src/domain.rs` and `crates/kernel/src/virtio.rs`
  - `VirtioGpu::process_ctrl` and `with_host_fb` in `crates/kernel/src/virtio.rs`
  - `Gpu2d` flush / dirty-rect paths in `crates/virtio-modern/src/gpu2d.rs`
- Do **not** modify `.cargo/config.toml`, `Cargo.toml`, or `crates/dom0-rt/Cargo.toml`.
- Do **not** change vCPU scheduling or core pinning yet (that belongs to Card 47.2).

## Deliverables
1. **Split Coarse `dom.dev_lock` into Per-Device Locks:**
   - Replace the single domain-wide `dev_lock` with independent locks per virtio subsystem (`gpu_lock`, `net_lock`, `blk_lock`, `input_lock`, `snd_lock`, plus console/misc if present) so a guest vCPU servicing `virtio-blk` or `virtio-net` exits never blocks on `virtio-gpu` flushes.
   - Enforce a strict non-nested lock discipline (never hold two device locks simultaneously; if both domain and device locks are needed, always acquire `domain -> device`).
2. **Drop Long `cli` Holds Around Host-FB Blits:**
   - Minimize the critical section in `VirtioGpu::process_ctrl` so LAPIC timer interrupts are not masked across full-viewport pixel copies.
   - Preserve `Gpu2d::coalesce_flush` behavior so burst redraws remain bounded.
3. **Verify & Commit:**
   - Rebuild: `cargo xtask iso --dom0-shell`
   - Run:
     - `bash scripts/gate-45.4.sh`
     - `bash scripts/gate-45.0.sh`
     - `bash scripts/gate-43.3.sh`
     - `cargo test -p hv-abi -p virtio-modern -p hvsh -p xtask`
     - `cargo fmt --all --check`
     - `bash scripts/guard.sh --clean`
   - Commit cleanly as Batch 47.1 and update tag `handoff-baseline`.
