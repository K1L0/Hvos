# Decisions
- 0.1: no default [build] target in .cargo/config.toml; xtask passes --target explicitly.
- 0.1: toolchain channel is "nightly" (unpinned). Pin to a dated nightly once Batch 1 builds.
- Every new host-testable crate must be added as a line in scripts/host-crates.txt.
- Environment: WSL2 Ubuntu 24.04, repo at ~/hvos. KVM availability: unknown (check /dev/kvm).
