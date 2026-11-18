# Decisions
- 0.1: no default [build] target in .cargo/config.toml; xtask passes --target explicitly.
- 0.1: toolchain channel is "nightly" (unpinned). Pin to a dated nightly once Batch 1 builds.
- Every new host-testable crate must be added as a line in scripts/host-crates.txt.
- Environment: WSL2 Ubuntu 24.04, repo at ~/hvos. KVM availability: unknown (check /dev/kvm).
- 0.3: Limine branch is v11.x-binary (newest `v*-binary` head per `git ls-remote`, commit 5be26a7).
  boot/limine.conf syntax must match that release's CONFIG.md.
- 1.2: limine crate is 0.6.5 (latest per `cargo search`; card said 0.5 but API changed in 0.6.x).
  Real API (0.6.5): `limine::BaseRevision::{new,is_supported,actual_revision}` (MAX_SUPPORTED=6);
  `limine::request::{HhdmRequest,MemmapRequest}::{new,response}`; `limine::{RequestsStartMarker,
  RequestsEndMarker}::new`. Card's "MemoryMapRequest" is actually `MemmapRequest`.
  `HhdmRespData{offset}`; `MemmapRespData::entries()->&[&memmap::Entry]`; `memmap::Entry{base,length,type_}`.
  Statics use `#[used]` + `#[unsafe(link_section=".requests")]` (edition 2024 unsafe wrapper).
- ENV: host CPU is AMD Ryzen 9 7900X (AMD-V). Phase 2 must use SVM (VMCB, VMRUN, NPT), NOT Intel VMX.
  xtask --kvm currently adds "+vmx"; change to "+svm" on AMD hosts when Batch 2 starts.
- ENV: host CPU is AMD Ryzen 9 7900X (AMD-V). Phase 2 must use SVM (VMCB, VMRUN, NPT), NOT Intel VMX.
  xtask --kvm currently adds "+vmx"; change to "+svm" on AMD hosts when Batch 2 starts.
