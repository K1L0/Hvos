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

Post-commit self-check 2026-11-26T19:54:45Z (commit c98fce84635156cec3aba0328872e16a18abca86):
guard.sh --clean=PASS before and after CI; protected-file diff against handoff-baseline empty.
CI exit 0: PASS: 2.7, PASS: 2.8, PASS: 2.9, ALL GATES PASSED (24), PASS: ci.
Evidence: target/autorun-27-ci.log lines 702-785; TCG #UD and KVM bad-VMCB/parity all PASS.
Attempt 2 (AUTORUN self-check mismatch):
Symptom: no FIRST FAILURE; AUTORUN loop 6b requires FIRST FAILURE: gate-2.8.sh after 2.7.
Hypothesis: pre-existing 2.8 implementation already satisfies both later gates.
Change: none; STOP under loop 8 rather than regress code, alter gates, or skip the self-check.
No DONE record claiming ci=ok for the workflow; no later task started.

Completion audit:
- Objective (a): 2.7/2.8/2.9 done plus clean guard and all-green CI. NOT achieved: 2.9 remains todo.
- Objective (b): an AUTORUN stop rule plus this RESULT report. Satisfied by loop 6b/8 above.
- Queue: 2.7 fixed and committed; 2.8 pre-existing done; 2.9 not advanced after failed self-check.
- Normalization: helper and both production OFF_EXIT_CODE reads verified; explicit unit tests PASS.
- Validation: step builds, fmt, task gate, TCG, KVM, post-commit guard and full CI executed.
- Prohibitions: no scripts, fixed tests, linker.ld, build.rs or AGENTS.md changes; no later cards/work.
- Report is the only uncommitted change; clean-guard evidence predates this required append.

RESULT: stopped at 2.7: AUTORUN requires gate-2.8 as first failure, but all gates pass.
TASKS: 2.7 done c98fce8; 2.8 previously done 7d50293; 2.9 todo (not started).
CHECKS: guard PASS before report; CI first failure: none, ALL GATES PASSED / PASS: ci; KVM PASS.
OPEN ISSUES: expected-failure rule conflicts with completed later code; stop report remains uncommitted.
NEXT: clarify AUTORUN's expected-failure rule, then resume at 2.8 verification and 2.9 sign-off.
