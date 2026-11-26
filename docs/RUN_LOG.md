# Run log (newest entries at the bottom; append only)

START 2.7 2026-11-26T19:52:27Z
Baseline: HEAD=16afb2b; clean tree; guard=PASS; /dev/kvm readable/writable; no stray QEMU.
Resume CI: FIRST FAILURE: gate-2.7.sh; normalize_exit_code absent at both OFF_EXIT_CODE reads.
Attempt 1 (baseline gate failure):
Symptom: KVM bad-VMCB case prints UNHANDLED exit=0xffffffff (UNKNOWN), not VMEXIT_INVALID.
Hypothesis: nested KVM supplies a 32-bit invalid-exit sentinel; both readers use the raw u64.
Change: add the shared normalization helper and apply it at both reads; preserve fixed tests and gates.
2.7 verification: kernel built after helper and reader changes; cargo fmt --all; guard=PASS.
Host tests: 2 normalization unit tests + 19 fixed layout tests pass.
gate-2.7.sh=PASS: TCG #UD and KVM bad VMCB; default kernel/ISO restored by gate trap.
Coverage audit: both production OFF_EXIT_CODE reads (run.rs and exit.rs) call normalize_exit_code.
Unit-test coverage uses explicit cargo test -p svm-defs --lib (PASS, 2 tests); the existing
manifest disables automatic lib tests, so ordinary cargo test/CI covers only the fixed integration tests.
