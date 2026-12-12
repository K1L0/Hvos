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

RESUME 2026-11-27T03:59:36Z: current AUTORUN queues Batch 3 (3.0 through 3.6).
Read current HANDOFF, AGENTS, PROGRESS, NPT, ABI and recent DECISIONS; Batch 2 tagged complete.
Baseline HEAD=5f0cd3b; working tree initially clean; guard --clean PASS; KVM readable/writable.
No stray QEMU; local target and Limine available. Next: baseline CI, then task 3.0.
Baseline CI exit 1; Batch 2 gates pass, including KVM parity; FIRST FAILURE: gate-3.0.sh.
Verified both production exit-code reads still normalize; reviewed protected-file staging history.
Baseline failure 1 for 3.0:
Symptom: gate-3.0.sh reports: add 'npt' to scripts/host-crates.txt.
Hypothesis: the Batch 3 stage omitted the host-crate entry required by its fixed gate.
Change: none; inspect the card and protected-file rules before implementation.
Read card 3.0 completely, gate-3.0.sh, and scripts/host-crates.txt.
Card 3.0 lines 2/6 requires the host-crate edit; gate line 6 requires an exact npt entry.
The current host-crate list contains only xtask, mm, svm-defs.
AUTORUN lines 28-29 requires STOP when scripts/* must change; guard line 6 protects all scripts.
STOP at 3.0: cannot satisfy both the card/gate and the explicit protection rule.
Marked 3.0 blocked; no implementation task started and no later task attempted.
No source/protected-file edits to revert; preserve append-only run-log evidence.
Final audit: only PROGRESS and RUN_LOG modified; git diff --check clean; guard (protection-only) PASS.
Protected-file diff against handoff-baseline empty; KVM still readable/writable.

RESULT: stopped at 3.0: required host-crate registration conflicts with AUTORUN's scripts protection.
TASKS: 3.0 blocked (no commit); 3.1-3.6 todo (not started).
CHECKS: initial guard --clean PASS; final protection guard PASS; CI first failure gate-3.0.sh; KVM parity PASS.
OPEN ISSUES: host-crate list lacks npt; required scripts edit is forbidden. Report/progress remain uncommitted.
NEXT: have a human reconcile host-crate registration with the protection policy and baseline, then resume 3.0.

GOAL RECHECK 2026-11-27T12:54:35Z (300-turn budget): HEAD remains 5f0cd3b.
Read current AUTORUN, PROGRESS, RUN_LOG, AGENTS, NPT, ABI, recent DECISIONS and Batch 3 handoff.
Existing uncommitted PROGRESS/RUN_LOG changes preserved; task 3.0 remains blocked.
Rechecked gate-3.0.sh line 6 and host-crates.txt: required npt entry still absent.
AUTORUN lines 28-29 and the explicit goal prohibit the required scripts edit; STOP still applies.
Protection guard PASS; diff --check clean; KVM readable/writable. No task or gate retry performed.
Completion audit: branch (a) not met (3.0 blocked, 3.1-3.6 todo, tree not clean).
Branch (b) met by current protected-file stop evidence and the RESULT below.
No protected files changed; this run only appends this report. No changes require reverting.

RESULT: stopped at 3.0: gate requires a scripts edit forbidden by AUTORUN and the goal.
TASKS: 3.0 blocked (no commit); 3.1-3.6 todo (not started).
CHECKS: protection guard PASS; clean guard not run (existing doc changes); CI not rerun; KVM accessible.
OPEN ISSUES: npt remains absent from the protected host-crate list; prior CI first failure was gate-3.0.sh.
NEXT: human must resolve the protected host-crate registration conflict before resuming.

START 3.0 2026-11-27T13:07:51Z
Baseline HEAD=a72a9bf; clean guard PASS; KVM readable/writable; host-crate exception now authorized.
Verified unchanged handoff/rules/reference files against prior reads; reviewed current decisions/progress.
Read all fixed npt tests before implementation; reviewing card/API and running baseline CI.
Baseline CI: first failure gate-3.0.sh; all earlier gates pass, including KVM parity.
Attempt 1 (baseline):
Symptom: gate requires npt in host-crates.txt.
Hypothesis: crate registration is not yet implemented.
Change: append npt under the newly authorized exception while implementing the crate.
Read card 3.0 completely; fixed-test rustfmt --check PASS without edits; source directory absent.
Next implementation step groups workspace registration, manifest and complete host-testable NPT API.
Implemented no_std allocation-free NPT API, registered workspace/host crate, and recorded Cargo.lock scope.
cargo test -p npt PASS: 21 fixed tests; covers mappings, permissions, large pages, overlap, range, unmap/remap.
Next: format, verify protected files unchanged, run gate-3.0.
cargo fmt --all complete; protection guard PASS; gate-3.0 PASS (21 tests and no_std release build).
Marked 3.0 done; requested independent read-only correctness review before continuing the queue.
Committed 521646f; review found no actionable correctness issues.
Post-commit clean guard PASS; CI first failure gate-3.1.sh (todo), all completed gates pass.
DONE 3.0 521646f checks: guard=ok ci=ok

START 3.1 2026-11-27T13:10:23Z
Next: read the full gmem card and fixed tests; no guest execution introduced by this task.
Read full card 3.1, fixed gmem tests and gate; fixed-test rustfmt --check PASS without edits.
STOP: fixed-test contradiction found before gmem implementation (AUTORUN stop condition line 27).
Exact assertions in crates/gmem/tests/gmem.rs:
  line 168: assert!(ram.bytes[0x4100..0x5900].iter().all(|&b| b == 0));
  line 175: assert_eq!(ram.bytes[0x5000], 0xAA);
The first zero_guest call maps GPA 0x100..0x1900 to HPA 0x4100..0x5900, which includes 0x5000.
The next call requests GPA 0x1000..0x3000 outside the first extent (0..0x2000), so it must Fault.
Card 3.1 lines 24-25 requires no partial write on Fault: byte 0x5000 must remain zero, not 0xAA.
Satisfying line 175 would violate both the earlier zero assertion and the card's no-write-on-Fault rule.
Marked 3.1 blocked; no gmem implementation or host-crate registration performed; no gate attempt needed.
Task 3.0 remains committed and verified; tasks 3.2-3.6 were not started. No task 3.1 source edits to revert.
Final audit: protection guard PASS; git diff --check clean; KVM accessible; only progress/run log uncommitted.
Completion checklist:
- Queue 3.0-3.6: 3.0 done at 521646f; 3.1 blocked by fixed-test contradiction; 3.2-3.6 todo.
- Task 3.0: complete card API implemented; 21 fixed tests and no_std gate PASS; static review clear.
- Post-commit guard --clean PASS; CI first failure gate-3.1.sh (then todo); no completed-task regression.
- Full-success branch (a) not reached: later tasks incomplete; final documentation updates leave tree dirty.
- Stop branch (b): AUTORUN line 27 applies; exact conflicting assertions documented and RESULT appended below.
- Protected files unchanged; only scripts change is the authorized npt host-crate line; no Batch 4 work.
- KVM Phase 2 parity passed in full CI; no new guest code; CPL != 0 hypercall path remains untested.

RESULT: stopped at 3.1: fixed zeroing test contradicts the no-write-on-Fault contract.
TASKS: 3.0 done 521646f; 3.1 blocked (no commit); 3.2-3.6 todo.
CHECKS: post-commit clean guard PASS; final protection guard PASS; CI first failure gate-3.1.sh; KVM parity PASS.
OPEN ISSUES: gmem test line 175 expects 0xAA where line 168 required zero; CPL != 0 path untested; stop docs uncommitted.
NEXT: human corrects the fixed test and its pinned hash/baseline, then resume 3.1.

START 3.1 2026-11-27T13:55:55Z
HEAD=9d1eaaf; human corrected fixed zeroing assertion and hash; clean guard PASS; KVM accessible.
Verified prior handoff/rules/NPT/ABI/decisions/card reads unchanged; reread current AUTORUN and corrected test.
Baseline CI passes completed gates including 3.0; FIRST FAILURE gate-3.1.sh.
Attempt 1 (baseline):
Symptom: gmem absent from host-crates.txt.
Hypothesis: task 3.1 registration and implementation remain absent.
Change: implement card 3.1 and append only gmem to host-crates.txt.
Next: dependency-free extent validation and bounded copy/zero API.
Implemented fixed-capacity extents, ordered validation, single-extent translation, copy and chunked zero.
cargo test -p gmem PASS (9 tests); cargo fmt --all; protection guard PASS; gate-3.1 PASS including no_std.
Marked 3.1 done; next commit and post-commit self-checks.
Committed 39c9f80; clean guard PASS; CI first failure gate-3.2.sh (todo); KVM parity passed.
DONE 3.1 39c9f80 checks: guard=ok ci=ok

START 3.2 2026-11-27T13:57:37Z
Next: read fixed ABI tests and complete card before implementation.
Read all ABI tests/card; fixed-test formatting checked without edits.
Registered hv-abi; implemented numbers, errno codecs, version helpers, enums and repr(C) structs.
cargo test -p hv-abi PASS (6 fixed tests). Next: document ABI, format and run gate.
Documented register/errno/version convention and struct offsets in ABI.md; cargo fmt --all complete.
Protection guard PASS; gate-3.2 PASS (6 tests, no_std build); marked 3.2 done.
Committed 072432a; clean guard PASS; CI first failure gate-3.3.sh (todo, missing Phase 3 skip line).
DONE 3.2 072432a checks: guard=ok ci=ok

START 3.3 2026-11-27T13:58:59Z
Next: read full card, fixed payloads and existing SVM/allocator APIs before guest changes.
DONE 3.3 7846b98 checks: guard=ok ci=skipped (per instruction; gate-3.3 PASS on attempt 1, TCG skip + KVM NPF)

START 3.4 2026-11-30T19:43:17Z
DONE 3.4 (this commit) checks: gate-3.4 PASS under KVM attempt 1; guard --clean run after commit; ci not run per instruction

START 3.5
DONE 3.5 gate-3.5 PASS under KVM attempt 1; guard pre-commit PASS; ci not run per instruction; CPL!=0 #GP path untested

START 3.6 2026-11-30T19:58:22Z
DONE 3.6 gate-3.6 PASS under KVM attempt 1; guard --clean run after commit; ci.sh not run per instruction
RESULT: all tasks done (3.6 completed; queue ends)
OPEN ISSUES: CPL!=0 #GP path untested
START 4.0 2026-12-01T01:19:29Z
DONE 4.0 gate-4.0 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 4.1 2026-12-01T01:22:18Z
DONE 4.1 gate-4.1 PASS attempt 2 (attempt 1 lost first 16 input bytes to FIFO clear; fixed FCR 0xC7->0x01); guard --clean run after commit; ci.sh not run per instruction
START 4.2 2026-12-01T01:30:58Z
DONE 4.2 gate-4.2 PASS attempt 1 (TCG+KVM); guard --clean run after commit; ci.sh not run per instruction
START 4.3 2026-12-01T01:49:36Z
DONE 4.3 gate-4.3 PASS attempt 1 (KVM+TCG); guard --clean run after commit; ci.sh not run per instruction
START 4.4 2026-12-01T02:06:55Z
DONE 4.4 gate-4.4 PASS attempt 2 (attempt 1: sched lacked [npf] line, added to sched.rs per DECISIONS); guard --clean run after commit; ci.sh not run per instruction
START 4.5 2026-12-01T02:12:38Z
DONE 4.5 gate-4.5 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 5.0 2026-12-01T02:34:40Z
DONE 5.0 gate-5.0 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 5.1 2026-12-01T02:36:58Z
DONE 5.1 gate-5.1 PASS attempt 1 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 5.2 2026-12-01T02:46:26Z
DONE 5.2 gate-5.2 PASS attempt 1 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 5.3 2026-12-01T03:08:10Z
DONE 5.3 gate-5.3 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 5.4 2026-12-01T03:10:43Z
DONE 5.4 gate-5.4 PASS attempt 1 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 5.5 2026-12-01T03:15:42Z
DONE 5.5 gate-5.5 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 6.0 2026-12-01T03:24:57Z
6.0 attempt 1: [exc] #PF addr=0xffff8000fee000f0 (write SVR). Hypothesis: Limine HHDM lacks APIC page. Change: debug page walk.
6.0 attempt 2: walk showed L4[256] ok, L3[3] ok (0x1ff78007), L2[503]=0 -> unmapped. Same #PF. No further gate runs allowed (limit 2).
RESULT: stopped: attempt limit (2). Untested fix in lapic.rs map_mmio() (2M UC PDE at L2[503]); build ok; not committed. OPEN: run gate-6.0 once more after approval.
DONE 6.0 2026-12-01T03:34:04Z
START 6.1 2026-12-01T03:34:46Z
DONE 6.1 gate-6.1 PASS (KVM; 1 gate run lost to a build error, 1 real run); guard --clean run after commit; ci.sh not run per instruction; earlier gates not re-run
START 6.2 2026-12-01T03:42:51Z
DONE 6.2 gate-6.2 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 6.3 2026-12-01T03:46:01Z
6.3 attempt 1: gate FAIL at "vm-create" expect; log shows 'help' typed as 'elp' -> "unknown command 'elp'" (first input byte lost), quit/bye/dom0 shutdown OK.
6.3 hypothesis: first byte arrives before/while UART init (crates/arch-x86_64 serial.rs / ConsoleRead in hypercall.rs); gate input has no leading \r. Fix is outside card Files; not attempted.
RESULT: stopped: gate needs fix outside card Files (kernel UART RX). xtask changes (iso --dom0-shell, xtask dom0-shell) built and left UNCOMMITTED. 1 of 2 attempts used. OPEN: approve editing serial.rs/hypercall.rs (DECISIONS line first) or adjust gate.
DONE 6.3 2026-12-01T03:48:03Z
START 6.4 2026-12-01T03:48:40Z
DONE 6.4 gate-6.4 PASS attempt 2 (attempt 1: per-char [hc] (d1) prefixes split expected strings; fixed by line-buffering Console in shell.rs); guard --clean run after commit; ci.sh not run per instruction
START 6.5 2026-12-01T03:51:03Z
DONE 6.5 gate-6.5 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 7.0 2026-12-01T04:03:47Z
7.0 attempt 1: gate FAIL: hv-abi/tests/hv_abi.rs:25 assert_eq!(Hc::from_u64(n), None) for n=22 -> left Some(GrantOffer). Test list `[5,6,15,22,30,32,100,MAX]` predates Batch 7.
7.0 hypothesis: fixed test is stale vs card 7.0/CHAN.md (22..=25 now valid). Not edited per rules; my code changes reverted (git checkout).
RESULT: stopped: fixed test looks wrong. OPEN: human must remove 22 from the None list in crates/hv-abi/tests/hv_abi.rs:24 (and could add 23..25), then rerun 7.0 (1 of 2 attempts used).
START 7.0 2026-12-01T04:09:13Z
DONE 7.0 gate-7.0 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 7.1 2026-12-01T04:10:51Z
DONE 7.1 gate-7.1 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 7.2 2026-12-01T04:14:27Z
DONE 7.2 gate-7.2 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 7.3 2026-12-01T04:17:00Z
DONE 7.3 gate-7.3 PASS attempt 1 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 7.4 2026-12-01T04:20:47Z
7.4 attempt 1: gate FAIL: frame leak free=125549 vs 125548 (chan-ping flow itself PASS).
7.4 hypothesis: first foreign map in dom0 allocs a PT for GPA 0x200000, recorded in dom0 allocs, freed only at dom0 destroy.
7.4 change: grant.rs reclaim_tables() frees empty recorded NPT tables after GrantUnmap and in cleanup_domain.
DONE 7.4 gate-7.4 PASS attempt 2 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 7.5 2026-12-01T04:31:31Z
DONE 7.5 gate-7.5 PASS attempt 1 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 8.0 2026-12-01T04:45:17Z
DONE 8.0 gate-8.0 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 8.1 2026-12-01T04:46:24Z
DONE 8.1 gate-8.1 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 8.2 2026-12-01T04:49:16Z
DONE 8.2 gate-8.2 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 8.3 2026-12-01T04:51:43Z
DONE 8.3 gate-8.3 PASS attempt 1 (gate is build-only; no runtime test); guard --clean run after commit; ci.sh not run per instruction
START 8.4 2026-12-01T04:54:49Z
DONE 8.4 gate-8.4 PASS attempt 1 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 8.5 2026-12-01T04:59:28Z
DONE 8.5 gate-8.5 PASS attempt 1 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 9.0 2026-12-01T05:14:27Z
DONE 9.0 gate-9.0 PASS attempt 2 (attempt 1: my own bad test assertion for used_ring_offset(0)); guard --clean run after commit; ci.sh not run per instruction
START 9.1 2026-12-01T05:16:08Z
DONE 9.1 gate-9.1 PASS attempt 1 (build-only gate); guard --clean run after commit; ci.sh not run per instruction
START 9.2 2026-12-01T05:19:05Z
DONE 9.2 gate-9.2 PASS attempt 1 (build-only gate); guard --clean run after commit; ci.sh not run per instruction
START 9.3 2026-12-01T05:21:46Z
DONE 9.3 gate-9.3 PASS attempt 1 (build-only gate); guard --clean run after commit; ci.sh not run per instruction
START 9.4 2026-12-01T05:26:27Z
DONE 9.4 gate-9.4 PASS attempt 1 (KVM); guard --clean run after commit; ci.sh not run per instruction
START 9.5 2026-12-01T05:30:08Z
DONE 9.5 gate-9.5 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 10.0 2026-12-01T05:52:21Z
10.0 attempt 1: gate FAIL: boot_params_layout_matches_linux_abi size 3820 != 4096 (new test passed).
10.0 hypothesis: BootParams in lib.rs lacks trailing pad after eddbuf (0xD00+0x1EC=0xEEC; need 0x114 more).
10.0 change: add `_pad9: [u8; 0x114]` to BootParams (lib.rs is in card Files).
DONE 10.0 gate-10.0 PASS attempt 2 (attempt 1: BootParams size 3820, added _pad9); guard --clean run after commit; ci.sh not run per instruction
START 10.1 2026-12-01T05:57:05Z
DONE 10.1 gate-10.1 PASS attempt 1 (build-only gate); guard --clean run after commit; ci.sh not run per instruction
START 10.2 2026-12-01T05:59:14Z
DONE 10.2 gate-10.2 PASS attempt 1 (build-only gate); guard --clean run after commit; ci.sh not run per instruction
START 10.3 2026-12-01T06:02:11Z
10.3 attempt 1: gate FAIL: crates/hv-abi/tests/hv_abi.rs:25 hypercall_numbers: left Some(DomLoadLinux), right None.
10.3 diagnosis: fixed test line 25 loops n in [5,6,15,26,30,32,..] asserting from_u64(n)==None, but card 10.3 requires from_u64(30)==Some(DomLoadLinux). Card and fixed test contradict; test not edited.
RESULT: stopped: fixed test looks wrong (needs human: remove 30 from the None list in hv_abi.rs, as was done for 22..=25 in f9e6f7f). Own changes reverted via git checkout.
START 10.3 2026-12-01T06:05:03Z
DONE 10.3 gate-10.3 PASS attempt 1 (second session; test reserved 30 in 6a93c26); guard --clean run after commit; ci.sh not run per instruction
START 10.4 2026-12-01T06:06:28Z
10.4 attempt 1: gate FAIL: guest printed banner then "initramfs: /etc/motd not found" (cpio walk failed).
10.4 hypothesis: hand-assembled startup_64 compared cpio magic dword with 0x30373037; "0707" bytes are LE 0x37303730.
10.4 change: fixed constant in xtask/src/iso.rs STARTUP_64 (re-assembled, 414 bytes).
DONE 10.4 gate-10.4 PASS attempt 2 (attempt 1: wrong cpio magic constant in guest code); guard --clean run after commit; ci.sh not run per instruction
START 10.5 2026-12-01T06:11:51Z
10.5 attempt 1: gate FAIL at "== gate-3.2.sh": "crates/hv-abi/tests/hv_abi.rs was modified (it is fixed)".
10.5 diagnosis: gate-3.2.sh line 5 pins a sha256 of hv_abi.rs; the file was changed by human commits f9e6f7f and 6a93c26 (before this task), so the pinned hash is stale. Not caused by 10.5 (docs-only). Gate not edited.
RESULT: stopped: earlier gate (3.2) broken independent of this task; a human must update the hash in gate-3.2.sh. docs/ABI.md + docs/LINUX_GUEST.md updates are done but uncommitted; 1 of 2 gate attempts used.
DONE 10.5 2026-12-01T12:49:16Z
START 11.0 2026-12-01T12:59:39Z
DONE 11.0 gate-11.0 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 11.1 2026-12-01T14:15:43Z
DONE 11.1 gate-11.1 PASS attempt 1 (build-only gate); guard --clean run after commit; ci.sh not run per instruction
START 11.2 2026-12-01T18:59:26Z
DONE 11.2 gate-11.2 PASS attempt 1 (build-only gate); guard --clean run after commit; ci.sh not run per instruction
START 11.3 2026-12-01T23:12:04Z
11.3 diagnosis: card requires Hc::DomConsoleInput = 31, but Hc::Shutdown = 31 already exists (hv-abi lib.rs, hypercall.rs, docs/ABI.md) and fixed test crates/hv-abi/tests/hv_abi.rs:18 pins (31, Hc::Shutdown). Card contradicts ABI + fixed test; two variants cannot share 31.
RESULT: stopped: card 11.3 number clash with Shutdown=31 (needs human: pick a free number e.g. 32 is pinned None in hv_abi.rs:24, so choose + update card/test). No code changed; gate not run.
START 11.3 2026-12-01T23:13:44Z
11.3 attempt 1: gate FAIL: crates/hv-abi/tests/hv_abi.rs:18 `(Hc::Shutdown),` is not a (u64, Hc) tuple (E0308, test does not compile); introduced by 2a12e09 which dropped the "31, " prefix.
11.3 diagnosis: fixed test is broken independent of my change; should read `(31, Hc::Shutdown),`. Test not edited; own changes reverted via git checkout.
RESULT: stopped: fixed test hv_abi.rs:18 malformed (needs human: restore `(31, Hc::Shutdown),` and refresh the sha256 pin in scripts/gate-3.2.sh). 1 of 2 gate attempts used.
START 11.3 2026-12-01T23:17:07Z
DONE 11.3 gate-11.3 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 11.4 2026-12-02T00:37:52Z
DONE 11.4 gate-11.4 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 11.5 2026-12-02T00:56:43Z
DONE 11.5 gate-11.5 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 12.0 2026-12-02T01:35:39Z
DONE 12.0 gate-12.0 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 12.1 2026-12-02T01:40:07Z
12.1 attempt 1: gate FAIL: host test of bin hvos-kernel compiled after making it test-buildable (Cargo.toml test=false removed, main.rs cfg(test) only mod cpuid) but link failed: cc: unrecognized command-line option '--no-dynamic-linker'.
12.1 diagnosis: crates/kernel/build.rs unconditionally emits -T linker.ld and --no-dynamic-linker, which breaks any x86_64-unknown-linux-gnu test link of hvos-kernel; build.rs is protected. Also bin had test=false and no_main/panic_handler, needing Cargo.toml+main.rs edits outside the card Files line.
RESULT: stopped: gate-12.1 unreachable without editing build.rs (needs human: make build.rs emit link args only when TARGET is x86_64-unknown-none, and approve Cargo.toml test=false removal + cfg(test) gating in main.rs). Own changes reverted via git checkout. 1 of 2 gate attempts used.
START 12.1 2026-12-02T01:49:12Z
DONE 12.1 gate-12.1 PASS attempt 2 (attempt 1 was a test off-by-one); leaf 0x40000000 deliberately unchanged (gate-8.4); guard --clean run after commit; ci.sh not run per instruction
RESULT: 12.1 done; guard first failed because cargo fmt altered protected build.rs; restored it byte-identical to 0958482.
NOTE: cargo fmt --all stripped a blank line in crates/kernel/build.rs (protected); restored to 0958482 content. fmt --check will flag it; human should format build.rs and re-pin baseline.
START 12.2 2026-12-02T01:56:28Z
DONE 12.2 gate-12.2 PASS attempt 1; guard --clean run after commit; ci.sh not run per instruction
START 12.3 2026-12-02T02:01:19Z
DONE 12.3 gate-12.3 PASS attempt 1; E820 kept at 3 entries for gate-10.4 guest; guard --clean run after commit; ci.sh not run per instruction
START 12.4 2026-12-02T02:23:48Z
NOTE: docs/PROGRESS.md was empty at HEAD (emptied by f8ec9e3); restored from 3484d6e before marking 12.4 doing.
12.4 attempt 1: gate FAIL: guest prints "uncompression error / -- System halted" from the bzImage decompressor (gzip and XZ both fail, so not codec-specific).
12.4 diagnosis: bzImage + initramfs boot fine under plain QEMU. In hvos the compressed input copy is intact and NPT/guest page tables are consistent; output goes wrong deterministically near 0x185eab3 (decoder input crossing GPA 0x1C00000, after on-demand #PF identity maps at 0x1200000..0x1800000). HPA 0x45b9000..0x4612000 is plain USABLE (no overlap). Clearing ERMS/FSRM and wbinvd did not help. Root cause not found.
RESULT: stopped: 12.4 blocked after 1 gate attempt (user asked to stop). Work is uncommitted: xtask build-linux-guest, vm-linux-real, uart RX gating, exception intercept off for Linux guests, CPUID leaf7 ERMS/FSRM mask. PROGRESS.md was empty at HEAD; restored from 3484d6e.
START 13.0 2026-12-03T19:44:07Z
13.0 attempt 1: gate FAIL: "error: unexpected argument '--dom0-shell' found / FAIL: kernel build" (scripts/gate-13.0.sh calls `build_iso --dom0-shell`; lib.sh build_iso forwards args to `cargo build`, which has no such flag).
13.0 diagnosis: gate bug independent of my change (gate-12.4 uses `--features dom0` + `cargo xtask iso --dom0-shell`). Not edited. Ran gate-13.0's QEMU step by hand with that build: HVOS_TSC_CAL_OK khz=4337201 source=pit, [xsave] xcr0=0x7, dom0>, HVOS_REAL_LINUX_READY, HVOS_REAL_OK, bye all present; no PANIC/UNHANDLED/[exc].
RESULT: stopped: gate-13.0.sh defective (needs human: build_iso args, e.g. use --features dom0 for cargo and xtask iso --dom0-shell). 1 of 2 attempts used. Implementation uncommitted (cpu.rs, cpuid.rs, domain.rs, sched.rs, main.rs, DECISIONS/PROGRESS/RUN_LOG).
START 15.0 2026-12-04T03:23:11Z
START 24.1 2026-12-07 23:28
DONE 24.1 gate-24.1 PASS attempt 3; attempts 1-2 failed dom0-side (guest `ip` applet broke the default.script lease config; fixed with reference-style ifconfig/route script) — guest lease 10.0.2.15 + ifconfig rc=0, nslookup 10.0.2.3, dom0 offers=1 acks=1 uplink_tx=5 uplink_rx=5, free=112130 before/after
DONE 24.2 gate-24.2 PASS (KVM, 19s) + gate-21.2 PASS; deterministic RSA-SHA256 signed APKINDEX.tar.gz + PAX-checksummed hvos-hello-1.0.0-r0.apk served over persistent HTTP/1.1 guestfwd, phase 1 offers=1 acks=1 uplink_tx=11 uplink_rx=9 dirty=328, phase 2 verified /usr/bin/hvos-hello survived reboot, free=112124 before/after
DONE 24.3 gate-24.3 PASS (KVM, 32s); vm-alpine-desktop --self-test: 128 MiB/pane + 2x64 MiB persistent slots, fb0=600,700 1:1, DHCP 10.0.2.15/10.0.2.16, inter-VM pong_rx=1, uplink=(10,8), dirty=(176,176), phase 2 persisted markers survived reboot, free=112107 before/after
DONE 24.4 gate-24.4 PASS (KVM, 51s): p233, p240, p241, p242, p243 parallel regression pass with zero leaked frames; docs/ALPINE.md, GUI_TERM.md, STORAGE.md, NET.md, DOM0.md updated for Batch 24; Batch 24 complete
DONE 25.0 gate-25.0 PASS (KVM, 12s) + gate-24.3 PASS; 128 MiB deterministic alpine-rootfs.img (sha256 unchanged on rebuild) + /etc/ssl/certs/ca-certificates.crt, CMOS RTC passthrough for dom0 -> hvos_epoch= cmdline sync, vm-alpine-clock-test utc=2026, free=112104 before/after
DONE 25.1 gate-25.1 PASS (KVM, 17s); virtio-modern 102/102 (incl. uplink_forwards_wan_tcp_tls_preserving_ip_and_tcp_headers), vm-alpine-https-test offers=1 acks=1 uplink_tx=4 uplink_rx=4 dropped=0 (HVOS_ALPINE_HTTPS_GUEST_SKIP_OFFLINE in offline sandbox), free=112100 before/after
DONE 25.2 gate-25.2 PASS (KVM, 22s); /etc/apk/repositories updated with dl-cdn main + community alongside 10.0.2.100, vm-alpine-upstream-apk-test phase 1+2 reboot persistence verified (HVOS_ALPINE_UPSTREAM_APK_OFFLINE_OK in offline sandbox), free=112096 before/after
DONE 25.3 gate-25.3 PASS (KVM, 24s); cargo xtask live-gui (--gtk/--vnc/--font-scale/--no-persist/--no-kvm/--dry-run) + 17/17 xtask tests, vm-alpine-desktop --workstation-test 600x700 HiDPI panes flushed px=(87520,87520) in 538 slices, free=112090 before/after
DONE 25.4 gate-25.4 PASS (KVM, 56s): p240, p241, p242, p243, p250, p251, p252, p253 parallel regression pass with zero leaked frames; README.md, docs/USAGE.md, ALPINE.md, NET.md, GUI_TERM.md, RELEASE_v1.0.0.md updated; fixed alpine-apk2 dummy slice before DISK_ATTACH; Batch 25 complete
DONE 26.0 gate-26.0 PASS (KVM -smp 4) + gate-25.0 PASS (-smp 1); [smp] 4 of 4 CPUs online (bsp apic=0), sys-info cpus=4, HVOS_SMP_OK online_cpus=4 apic_ids=[0,1,2,3], free=111940 before/after
DONE 26.1 gate-26.1 PASS (KVM -smp 4) + gate-26.0 PASS + gate-25.0 PASS (-smp 1); [smp] 4 of 4 CPUs online (bsp apic=0, ap_svm=3), vm-smp-test -> HVOS_VM_SMP_OK dom_a=2 apic_a=1 dom_b=3 apic_b=2, free=111861 before/after
DONE 26.2 gate-26.2 PASS (KVM NVMe) + gate-22.2 PASS (virtio-blk fallback); [nvme] 00:04.0 bar0=0xfeb90000 vs=0x10400 dstrd=4 lba=512B sectors=65536, host-nvme-probe -> HVOS_HOST_NVME_OK sectors=65536, free=111809 before/after
DONE 26.3 gate-26.3 PASS (KVM -smp 4 + 280 MiB NVMe, 25s) + gate-24.3 PASS; [smp] 4 of 4 CPUs online (ap_svm=3), [nvme] sectors=573440, vm-alpine-desktop --smp-test -> 125 distinct-APIC concurrent rounds apics=(1,2), nvme_synced=(160,160) reloaded after RAM-slot release, HVOS_ALPINE_SMP_OK, free=111776 before/after
DONE 26.4 gate-26.4 PASS (KVM, 39s): p250, p251, p252, p253, p260, p261, p262, p263 parallel regression pass with zero leaked frames; docs/BOOK.md (Chapters 11-12), README.md, USAGE.md, ABI.md, STORAGE.md, RELEASE_v1.0.0.md updated; Batch 26 complete
DONE 27.0 gate-27.0 PASS (KVM) + virtio-modern 103/103 + xtask 17/17; Hc::DomSetCaps=43 + SEC_AUDIT 64-entry ring + NetSwitch WAN/peer cap enforcement, sec-cap-test -> [sec-audit] seq=1 deny dom=2 op=22 cap=0x20, HVOS_SEC_CAP_OK dom_denied=2 audit_entries=1 dom_allowed=3, free=111782 before/after
DONE 27.1 gate-27.1 PASS (KVM, 18s); Hc::DomClipboard=44 + vsock port 1235 isolated clip_out/clip_in + /bin/hvos-clip + Ctrl+Shift+C/V + [CLIP:] status bar badge, vm-clipboard-test -> HVOS_CLIP_A_STAGED, HVOS_CLIP_B_ISOLATED, [sec-audit] deny dom=3 op=44 cap=0x8, HVOS_CLIP_B_RECEIVED, HVOS_CLIPBOARD_OK src=2 dst=3 bytes=20, free=111589 before/after
DONE 27.2 gate-27.2 PASS (KVM, 19s); RpcPolicyTable (default-deny) + Hc::DomFileXfer=45 + vsock port 1236 + /bin/hvos-filexfer, vm-qrexec-test -> [sec-audit] deny dom=2 op=45 cap=0x10, HVOS_VMCOPY_OK src=2 dst=3 bytes=31 fnv64=0x7d19a8b47eca08a6, HVOS_QREXEC_B_VERIFIED path=/home/user/QubesIncoming/dom2/secret.txt, HVOS_QREXEC_OK, free=111394 before/after
DONE 27.3 gate-27.3 PASS (KVM -smp 4 + 280 MiB NVMe) + gate-26.3 PASS; WORK vs air-gapped VAULT trust zones + [WORK]/[VAULT] status bar + SMP atomic Uart16550, vm-alpine-desktop --qubes-test -> HVOS_QUBES_VAULT_AIRGAP_OK, HVOS_QUBES_WORK_READY, audit=2, HVOS_VMCOPY_OK, HVOS_QUBES_VAULT_VERIFIED, HVOS_ALPINE_QUBES_OK cpus=4 apics=(1,2) dropped=2 audit=2 nvme_flushed=(160,192), free=111364 before/after
DONE 27.4 gate-27.4 PASS (KVM, 38s): p260, p261, p262, p263, p270, p271, p272, p273 parallel regression pass with zero leaked frames; docs/BOOK.md Chapter 13 + README.md + USAGE.md + ABI.md updated; Batch 27 complete
DONE 28.0 gate-28.0 PASS (KVM, 28s) + virtio-modern 105/105; TabManager (MAX_TABS=4, Tabbed/Split) + FOCUS_DRAW_TABS=8 + render_status_bar_tabs + KeyAction::TabSelect(1..=4)/ToggleViewMode + HidBridge, vm-tabs-test -> 3 tabs (WORK/VAULT/DEV) Split->Tabbed(1->2->3->1)->Split hotkeys=5 bar_px=60883 px=(6988928,6687007,7939456), HVOS_TABS_OK, free=111338 before/after
DONE 28.1 gate-28.1 PASS (KVM, 28s) + virtio-modern 106/106; KeyAction::TabNew/TabClose + TabSession (tab_open/tab_close/compact_remove/NetFabric::unbind) + tab-open/tab-close + HidBridge Ctrl+T/Ctrl+W, vm-tab-lifecycle-test -> WORK(d2,10.0.2.15,px=5700) VAULT(d3,10.0.2.16,airgap,px=2865) DEV(d4,10.0.2.17,px=2865) -> Ctrl+W closed VAULT -> Ctrl+T reused 10.0.2.16 (slices=310), HVOS_TAB_LIFECYCLE_OK, free=111313 before/after
DONE 28.2 gate-28.2 PASS (KVM, 28s) + virtio-modern 106/106; KeyAction::DispTabNew (Ctrl+Shift+T) + TrustZone::Disposable + DispVmPool + dispvm-open/vm-dispvm-test -> prewarmed=d2 instant_handoff=true HVOS_DISP1_SECRET -> Ctrl+W nvme_flushes=0 -> disp2=d3 HVOS_DISP2_CLEAN -> HVOS_DISPVM_OK, free=111304 before/after
DONE 28.3 gate-28.3 PASS (KVM -smp 4 + 280 MiB NVMe, 29s) + gate-27.3 PASS (20s); DOM_DISPVM + vm-open-dispvm (hvos.OpenInDispVM) + vm-alpine-desktop --tabs-test + 16 MiB kernel heap -> HVOS_TABS_WORK_READY + HVOS_TABS_VAULT_AIRGAP_OK + sec-audit deny + HVOS_OPEN_IN_DISPVM_OK (30B) + HVOS_TABS_DISP_VERIFIED + Ctrl+W disp_nvme=0 + nvme_flushed=(112,96) + HVOS_ALPINE_TABS_OK cpus=4 apics=(1,2), free=109044 before/after
DONE 28.4 gate-28.4 PASS (KVM, 64s): p270, p271, p272, p273, p280, p281, p282, p283 parallel regression pass with zero leaked frames; vm-alpine-desktop --tabs + live-gui (-smp 4 + NVMe); docs/BOOK.md Chapter 14 + README.md + USAGE.md + GUI_TERM.md updated; Batch 28 complete
DONE 29.0 gate-29.0 PASS (KVM, 34s); CAP_NET_DRV=1<<6 + HostNetIo delegation + NetVmSession (sys-net + grant-backed hvchan rings), sys-net-test -> [sec-audit] seq=1 deny dom=2 op=37 cap=0x40 + WORK 10.0.2.15 HVOS_HOST_HTTP_OK via sys-net d3 (uplink_tx=5, uplink_rx=4) -> HVOS_SYSNET_OK, free=109043 before/after
DONE 29.1 gate-29.1 PASS (KVM e1000e, no virtio-net) + gate-29.0 PASS (virtio-net fallback); [e1000e] 00:03.0 id=8086:10d3 bar0=0xfeb80000 mac=52:54:00:12:34:56 link=up, [host-net] backend=e1000e, host-e1000e-probe -> HVOS_HOST_E1000E_OK mac=52:54:00:12:34:56 gw=52:55:0a:00:02:02, free=108994 before/after
DONE 29.2 gate-29.2 PASS (KVM e1000e 192.168.76.0/24, 36s, virtio-modern 107/107) + gate-29.0 PASS; RFC 2131 DhcpClient + ARP router discovery + NetSwitch L3 SNAT/DNAT + dynamic DNS, sys-net-dhcp-test -> ip=192.168.76.50 gw=192.168.76.2 dns=192.168.76.3 gw_mac=52:55:c0:a8:4c:02 lease=86400s uplink=(4,5) HVOS_SYSNET_DHCP_GUEST_OK + HVOS_SYSNET_DHCP_OK, free=108971 before/after
DONE 29.3 gate-29.3 PASS (KVM -smp 4 -m 1024M + 280 MiB NVMe + e1000e 192.168.76.0/24, 63s) + gate-28.3 PASS (25s); NetVmSession::restart + sys-net-restart + vm-alpine-desktop --sysnet-test -> HVOS_SYSNET_WORK_PRE_OK, HVOS_SYSNET_VAULT_PRE_AIRGAP_OK, hot-restarted sys-net d2 -> d5 (WORK d3 & VAULT d4 uninterrupted), HVOS_SYSNET_WORK_POST_OK, HVOS_SYSNET_VAULT_POST_AIRGAP_OK, HVOS_SYSNET_RECOVERY_OK old_sysnet=d2 new_sysnet=d5 ip=192.168.76.50 uplink_pre=(4,5) uplink_post=(8,10) dropped=3 nvme_flushed=2, COM1 non-blocking LSR=0xFF fallback + docs/HARDWARE.md, free=239999 before/after
DONE 29.4 gate-29.4 PASS (KVM, 108s): p280, p281, p282, p283, p290, p291, p292, p293 parallel pass with zero leaked frames; 1264x752 1:1 ViewMode::Tabbed default + DomGpuMode sync + KeyAction::QuitDesktop (Ctrl+Shift+Q) clean return to dom0>; docs/BOOK.md Chapter 15 (v2.0.0) + README.md + USAGE.md + GUI_TERM.md + HARDWARE.md updated; Batch 29 complete
DONE 30.0 gate-30.0 PASS (KVM -m 1536M, 22s, virtio-modern + xtask tests PASS); TrustZone::GuiWork (256 MiB) + tab-open gui + live-gui -m 1536M + 1264x752/600x752 pointer rounding, vm-gui-profile-test -> HVOS_GUI_MEM_OK mem_kb=243708, HVOS_VAULT_MEM_OK mem_kb=49436, HVOS_GUI_PTR_OK bytes=24, HVOS_GUI_PROFILE_OK gui=d2(256MiB) vault=d3(64MiB) ptr_fwd=8 delivered=32, free=371105 before/after
DONE 30.1 gate-30.1 PASS (KVM -m 1536M, 14s, xtask 20/20); build-alpine-gui (Xorg fbdev + Openbox + PCManFM + Dillo) + --gui-rootfs ISO staging + vm-alpine-xorg-test -> HVOS_XORG_OPENBOX_OK mode=1264,752, HVOS_XORG_TAB_OK dom=d2 ram=256MiB mode=1264x752 px=21880, free=371100 before/after
DONE 30.2 gate-30.2 PASS (KVM -m 1536M, 16s, virtio-modern + xtask 21/21); fbdoom/freedoom1.wad packaging + /bin/hvos-doom + Ctrl+Shift+D (KeyAction::DoomTabNew) + doom-tab + vm-doom-test -> HVOS_FBDOOM_OK mode=1264x752, HVOS_FBDOOM_INPUT_OK key=28, HVOS_DOOM_TAB_OK dom=d2 px_before=950528 px_after=1901056, free=371090 before/after
DONE 30.3 gate-30.3 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 25s) + gate-29.3 PASS (59s); vm-alpine-desktop --gui + --gui-test -> HVOS_GUI_WS_OPENBOX_OK, HVOS_GUI_WS_CLIP_OK, HVOS_GUI_WS_VAULT_AIRGAP_OK, HVOS_FBDOOM_OK, HVOS_FBDOOM_INPUT_OK, HVOS_ALPINE_GUI_WORKSTATION_OK gui=d2(256MiB) vault=d3(64MiB) disp=d4 px=(21880,603840) dropped=1 disp_nvme=0 nvme_flushed=2, free=370887 before/after
DONE 30.4 gate-30.4 PASS (KVM, 63s): p290, p291, p292, p293, p300, p301, p302, p303 parallel pass with zero leaked frames; docs/BOOK.md Chapter 16 (v2.1.0) + README.md + USAGE.md + GUI_TERM.md updated; Batch 30 complete
DONE 31.0 gate-31.0 PASS (KVM, hv-abi + linux-boot unit tests PASS) + gate-26.1 PASS; MAX_VCPUS_PER_DOM=4, Hc::DomSetVcpus=46 (VCPU_OP_SET_COUNT/QUERY/READ_MADT), ApVcpu per-vCPU 4 KiB VMCB + Vlapic + Msrs, dynamic guest ACPI MADT build_tables_for_vcpus, vm-madt-smp-test -> HVOS_GUEST_MADT_SMP_OK dom=d2 vcpus=2 bsp_state=1 ap_state=2 vmcb0=0x3668000 vmcb1=0x366f000 madt_len=142 madt_lapics=2, free=108725 before/after
DONE 31.1 gate-31.1 PASS (KVM -smp 4, vlapic 7/7 + hv-abi + linux-boot tests PASS) + gate-31.0 PASS; vlapic ICR_LOW/ICR_HIGH (0x300/0x310) + x2APIC MSR 0x830 + IRR->ISR->EVENTINJ, Domain::deliver_ipi (INIT/SIPI real-mode CS:IP + FIXED) + swap_active_vcpu multi-vCPU round-robin, vm-guest-ipi-test -> HVOS_GUEST_IPI_OK dom=d2 ap_cnt=1 ipi_cnt=1 vec=0x41 bsp_state=3 ap_state=3, free=108713 before/after
DONE 31.2 gate-31.2 PASS (KVM -smp 4 -m 1536M, 16s) + gate-31.1 PASS; CONFIG_SMP=y/NR_CPUS=4, vlapic LDR/DFR + logical flat IPI, CPUID per-vCPU APIC ID/core count, IOAPIC route_gsi_target + Domain::raise_gsi, DOM_DEV_LOCKS + SMP_VCPU_QUEUE parallel host AP execution (run_ap_vcpu_parallel), vm-alpine-smp-test -> smp: Brought up 1 node, 2 CPUs + HVOS_LINUX_SMP_OK nproc=2 online=0-1 w1=19900 w2=19900 + HVOS_ALPINE_SMP_TAB_OK dom=d2 vcpus=2 host_apic=1 slices=159, free=370741 before/after
DONE 31.3 gate-31.3 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 28s) + gate-31.2 PASS; TrustZone::GuiWork guest_vcpus=2 + TabEntry.vcpus + TabSession::tab_open_custom vCPU wiring + hvos_gui_smp_ws=gui + vm-alpine-desktop --smp-test -> HVOS_XORG_OPENBOX_OK, HVOS_GUI_SMP_NPROC_OK nproc=2 online=0-1, HVOS_GUI_WS_VAULT_AIRGAP_OK (dropped=2), HVOS_FBDOOM_OK, HVOS_FBDOOM_INPUT_OK, Ctrl+W disp_nvme=0, nvme_flushed=2, HVOS_GUI_SMP_WORKSTATION_OK gui=d2(2vcpu,256MiB) vault=d3(1vcpu,64MiB) disp=d4(1vcpu) px=(301920,603840), free=370714 before/after
DONE 31.4 gate-31.4 PASS (KVM, 65s): p300, p301, p302, p303, p310, p311, p312, p313 parallel regression pass with zero leaked frames; fixed -smp 1 round-robin IOAPIC destination routing (vcpu_ldr/set_vcpu_irr/prepare_virq hhdm); docs/BOOK.md Chapter 17 (v2.2.0) + README.md + docs/USAGE.md + docs/ABI.md updated; Batch 31 complete
DONE 32.0 gate-32.0 PASS (KVM -smp 4 -m 1536M, 18s) + gate-31.3 PASS (25s); host_blk GUI_DISK RO (VIRTIO_BLK_F_RO) + DISK_ATTACH_GUI_RO=9 + guest 00:07.0 VirtioBlkRo (/dev/vdb, BAR0 0xC0C1, BLK2_GSI=11) + IOAPIC unmask level-IRQ reassert + guest /init /mnt/gui RO mount & symlinks, vm-gui-disk-test -> [host-blk] gui-rootfs ro io=0xc080 sectors=524288 + HVOS_GUI_ROOTFS_MOUNT_OK dev=/dev/vdb mount=/mnt/gui wad=/mnt/gui/usr/share/doom/freedoom1.wad ro=1 nproc=2 + HVOS_GUI_DISK_TAB_OK dom=d2 vcpus=2 sectors=524288, free=370707 before/after
DONE 32.1 gate-32.1 PASS (KVM -smp 4 -m 1536M, 38s) + gate-32.0 PASS (16s); 512 MiB gui-rootfs.ext4 (151 Alpine X11 APKs) + Linux 6.12.10 X11 config + modesetting/evdev xorg-hvos.conf + openbox autostart, vm-real-xorg-test -> [virtio-gpu] scanout flush: flushes=5 px=4752640 + HVOS_REAL_XORG_SESSION_OK display=:0 ob=1 xterm=1 pcmanfm=1 + HVOS_REAL_XORG_TAB_OK dom=d2 vcpus=2 ram=256MiB mode=1264x752 px=80 input_sent=7, free=370676 before/after
DONE 32.1b gate-32.1 PASS (KVM -smp 4 -m 1536M, 38s); xsetroot + #162436 PCManFM desktop wallpaper + /root/.config/openbox/rc.xml + DISPLAY=:0 socket readiness & explicit xterm/pcmanfm fallback, vm-real-xorg-test -> nonzero=950528, HVOS_REAL_XORG_SESSION_OK display=:0 ob=1 xterm=1 pcmanfm=1, HVOS_REAL_XORG_TAB_OK dom=d2 vcpus=2 ram=256MiB mode=1264x752 px=1901002 input_sent=7, free=370676 before/after
DONE 32.2 gate-32.2 PASS (KVM -smp 4 -m 1536M, 26s) + gate-32.1 PASS (38s); static fbDOOM (evdev /dev/input/event0 + FBIOPAN_DISPLAY flush) + real 28.8 MiB freedoom1.wad in gui-rootfs.ext4, vm-real-doom-test -> HVOS_REAL_DOOM_WAD_OK bytes=28795076, Auto-scaling 3 (960x600), HVOS_REAL_DOOM_TAB_OK dom=d2 px_before=576000 px_after=40896000 input_sent=10 nvme_flushes=0, Ctrl+W close, free=370673 before/after
DONE 32.3 gate-32.3 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 51s) + gate-32.2 PASS (27s); TabProfile (Cli/Xorg/Doom) + tab-open <zone> [cli|xorg|doom] + vm-alpine-desktop --apps-test -> [sec-audit] seq=1 deny dom=3 op=44 cap=0x4, HVOS_GUI_WS_VAULT_AIRGAP_OK, HVOS_REAL_DOOM_WAD_OK bytes=28795076, HVOS_REAL_XORG_SESSION_OK display=:0 ob=1 xterm=1 pcmanfm=1, HVOS_REAL_APPS_WORKSTATION_OK gui=d2(2vcpu,256MiB,xorg) vault=d3(1vcpu,64MiB,cli) disp=d4(1vcpu,64MiB,doom) px=(603786,29248000) dropped=2 clip_bytes=19 disp_nvme=0 nvme_flushed=2, free=370647 before/after
DONE 32.4 gate-32.4 PASS (KVM, 125s): p310, p311, p312, p313, p320, p321, p322, p323 parallel regression pass with zero leaked frames; docs/BOOK.md Chapter 18 (v2.3.0) + README.md + docs/USAGE.md + docs/ABI.md updated; Batch 32 complete
DONE 33.0 gate-33.0 PASS (KVM -smp 4, 16s, hv-abi PASS) + gate-32.3 PASS; SND_ATTACH=10 + PCI 00:08.0 1AF4:1019 (subsys 0x0019, class 0x040100, BAR0 0xC0E1 + BAR4 0xFE00_C004, SND_GSI=12) + VirtioSnd (virtio_snd.rs: JACK_INFO/PCM_INFO/CHMAP_INFO, control/event/tx/rx vqs) + CONFIG_SND_VIRTIO=y, vm-snd-probe-test -> ALSA #0 VirtIO SoundCard + HVOS_VIRTIO_SND_PROBE_OK dev=/dev/snd/pcmC0D0p pci=00:08.0 id=1af4:1019 + HVOS_VIRTIO_SND_HOST_OK dom=d2, free=108476 before/after
DONE 33.1 gate-33.1 PASS (KVM -smp 4, 17s, hv-abi + xtask 21/21 PASS) + gate-33.0 PASS; VirtioSnd PCM state machine (SET_PARAMS/PREPARE/START/STOP/RELEASE) + 64 KiB TX ring drain + SND_STATS=11/SND_DRAIN=12/SndStats + /bin/hvos-snd-test ALSA ioctl 440 Hz sine wave, vm-snd-pcm-test -> HVOS_VIRTIO_SND_PCM_GUEST_OK frames=12288 rate=48000 ch=2 + HVOS_VIRTIO_SND_PCM_OK dom=d2 tx_bytes=49152 tx_frames=12288 nonzero=23796 drained=4096 drained_nz=3968 rate=48000 ch=2, free=108443 before/after
DONE 33.2 gate-33.2 PASS (KVM -smp 4 -m 1536M, 26s, hv-abi + xtask 22/22 PASS) + gate-33.1 PASS; bare-metal Intel AC97 (8086:2415) host_audio.rs + focus-gated host_audio_pump (SND_PUMP=13) + QEMU AC97 audiodev + VirtioSnd 5ms TSC period pacing (BSP+AP) + alsa-lib/alsa-utils/asound.conf in gui-rootfs.ext4 (160 pkgs), vm-snd-alsa-test -> [host-audio] ac97 00:05.0 + HVOS_VIRTIO_SND_ALSA_GUEST_OK card=0 aplay=1 + HVOS_VIRTIO_SND_ALSA_OK fg=d2 bg=d3 backend=1 fg_bytes=49152 fg_nz=23796 muted_bg_bytes=49152 muted_bg_samples=24576 dma=24, free=370541 before/after
DONE 33.3 gate-33.3 PASS (KVM -smp 4 -m 1536M, 26s, hv-abi + xtask 22/22 PASS) + gate-33.2 PASS; SND_ATTACH on [GUI]/[DISP] + live SND_PUMP in run_alpine_{tabs,gui}_live + static fbDOOM ALSA ioctl DMX SFX mixer (i_sound_alsa.c) + hvos_gui=doom removing -nosound, vm-audio-test -> [host-audio] ac97 00:05.0 + HVOS_REAL_DOOM_WAD_OK bytes=28795076 + HVOS_REAL_DOOM_AUDIO_ENABLED dev=/dev/snd/pcmC0D0p + HVOS_DOOM_AUDIO_OK dom=d2 px=78912000 backend=1 fg_bytes=69632 fg_nz=34648 dma=34 nvme_flushes=0, Ctrl+W close, free=370532 before/after
DONE 33.4 gate-33.4 PASS (KVM, 118s): p320, p321, p322, p323, p330, p331, p332, p333 parallel regression pass with zero leaked frames; docs/BOOK.md Chapter 19 (v2.4.0) + README.md + docs/USAGE.md + docs/ABI.md updated; Batch 33 complete
DONE 34.0 gate-34.0 PASS (KVM -smp 4 -m 1536M, 44s, hv-abi 17/17 + virtio-modern 111/111 + xtask 23/23 PASS) + gate-33.3 PASS (23s); 32px Cyber-Druid top bar (#0B0F17, trust-zone palette, 2px focus border, [+ TAB], right-aligned vCPU/RAM/SND:ON|MUTE HUD via compositor.rs + TabBarReq.hud_telemetry) + Openbox CyberDruid theme/menu.xml/rc.xml/autostart + /usr/share/themes/CyberDruid symlink, vm-theme-hud-test -> HVOS_CYBER_DRUID_THEME_OK theme=CyberDruid menu=1 + HVOS_REAL_XORG_SESSION_OK display=:0 ob=1 xterm=1 pcmanfm=1 + HVOS_CYBER_DRUID_HUD_OK gui=d2(2vcpu,SND:ON) vault=d3(1vcpu,SND:MUTE) free_mib=1094 bar_px=60625 px=1901002, free=370539 before/after
DONE 34.1 gate-34.1 PASS (KVM -smp 4 -m 1536M, 24s, hv-abi 17/17 + virtio-modern 112/112 + xtask 23/23 PASS) + gate-34.0 PASS (42s); DirtyRect + 1:1 row-diff virtio-gpu blits + FOCUS_BLIT_SURFACE/FOCUS_PERF_STATS + lock-free xAPIC EOI/TPR fast-path + RDTSC passthrough + HidBridge/FOCUS_SET modifier release + pre-warmed /var/cache/fontconfig, vm-perf-bench -> HVOS_PERF_RDTSC_OK dt=304654 + HVOS_PERF_SHIFT_OK shift_held=0 key1=1 keydot=1 + HVOS_PERF_OPT_OK dom=d2 flushes=13 dirty=10 full_px=12356864 actual_px=4206592 blit_reduction_pct=65 surface_px=950528 fast_apic_exits=3889 rdtsc_passthrough=1, free=370486 before/after
DONE 34.2 gate-34.2 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 36s, hv-abi 17/17 + virtio-modern 114/114 + xtask 23/23 PASS) + gate-34.1 PASS (24s); FOCUS_DRAW_LAUNCHER=11 + Ctrl+N/[+ TAB] modal overlay + Ctrl+Shift+V policy-gated keyboard paste + /mnt/nvme/home -> /home bind-mount, vm-qol-test -> [sec-audit] deny dom=3 + [sec-audit] allow dom=2 bytes=20 + HVOS_QOL_HOME_WRITE_OK + HVOS_QOL_HOME_PERSIST_OK val=HVOS_HOME_NVME_34_2 + HVOS_WORKSTATION_QOL_OK gui=d2->d5 vault=d3 launcher_px=153861 paste=(allow:1,deny:1) nvme_sectors=248, free=370440 before/after
DONE 34.3 gate-34.3 PASS (KVM -smp 4 -m 1536M + 280 MiB NVMe, 67s) + gate-34.2 PASS (33s); vm-alpine-desktop --showcase-test -> [host-audio] ac97 + [host-blk] gui-rootfs ro + [sec-audit] deny dom=3 / allow dom=2 + HVOS_CYBER_DRUID_THEME_OK + HVOS_REAL_XORG_SESSION_OK + HVOS_REAL_DOOM_WAD_OK + HVOS_REAL_DOOM_AUDIO_ENABLED + HVOS_SHOWCASE_WORKSTATION_OK gui=d2(2vcpu,256MiB,xorg) vault=d3(1vcpu,64MiB,cli) disp=d4(1vcpu,64MiB,doom) px=(308394,7877760) audio_bytes=12288 blit_reduction_pct=92 fast_apic=17893 paste_allow=1 dropped=2 disp_nvme=0 nvme_flushed=2, free=370432 before/after
DONE 34.4 gate-34.4 PASS (KVM, 138s): p330, p331, p332, p333, p340, p341, p342, p343 parallel regression pass with zero leaked frames; docs/BOOK.md Chapter 20 (v2.5.0) + README.md + docs/USAGE.md + docs/ABI.md updated; Batch 34 complete
DONE 35.0 gate-35.0 PASS (KVM, 10s, hv-abi + xtask 24/24 PASS) + gate-34.3 PASS (58s); xtask/src/usb.rs pure-Rust GPT+FAT32 ESP (\EFI\BOOT\BOOTX64.EFI, limine.conf timeout:2, hvos-kernel, dom0.elf) + EF02 BIOS Boot (limine bios-install) -> target/hvos-usb.img (66 MiB, sgdisk clean); nvme.rs LBA 0 HVOSNVME safe-probe guard (safe_ro=1, -EPERM + HVOS_NVME_SAFEGUARD_BLOCKED) + HOST_BLK_{SAFEGUARD_STATUS,NVME_FORMAT,NVME_SET_SAFE_RO} + nvme-format-hvos + vm-nvme-safeguard-test -> HVOS_NVME_SAFEGUARD_OK + HVOS_NVME_SAFEGUARD_TEST_OK sectors=65536 lba0=HVOSNVME, free=108295 before/after
DONE 35.1 gate-35.1 PASS (KVM -M q35 -smp 2, 10s, hv-abi + xtask 24/24 PASS) + gate-35.0 PASS; acpi::discover_hw (XSDP/RSDP + EBDA fallback, MADT LAPIC/IOAPIC, MCFG 0xb0000000, HPET 0xfed00000) + HPET/CPUID/PIT TSC calibration (HVOS_TSC_CAL_OK khz=4699882 source=hpet) + pci::host_init ECAM scan (bridge=8086:29c0 devices=9) + FOCUS_HW_INFO=12/HwInfo + dom0 Ps2ShellInput post-GUI AUX-discard & modifier reset, vm-q35-boot-test -> HVOS_Q35_ACPI_TSC_OK ps2_post_gui=1, free=108276 before/after
|DONE 35.2 gate-35.2 PASS (KVM -M q35 -smp 2 + NVMe + NIC, 10s, hv-abi + xtask 24/24 PASS) + gate-35.1 PASS; FOCUS_HW_REPORT=13 + 128B HwReport + cpuid::svm_caps + pci::hw_report + dom0 hw-report -> CPU/SVM (svm=1 npt=1 nrips=1 asids=16), RAM (422/32768 MiB), ACPI/PCIe (mcfg=0xb0000000 bridge=8086:29c0 pci_devs=10), NVMe (00:06.0 1b36:0010 safe_ro=1), NIC (00:02.0 1af4:1000 virtio-net link=up), HVOS_HW_REPORT_OK, free=108255 before/after
|DONE 35.3 gate-35.3 PASS (KVM -M q35 -smp 4 -m 2048M); xtask/src/qemu.rs OVMF discovery (find_ovmf_code) + run_uefi_q35; USB image (target/hvos-usb.img) boots via OVMF (/usr/share/OVMF/OVMF_CODE_4M.fd) on Q35 UEFI, reaches dom0>, ACPI/PCIe ECAM discovered; hw-report runs (HVOS_HW_REPORT_OK cpus=4); [GUI]+[VAULT] workstation launches (HVOS_ALPINE_GUI_WORKSTATION_OK, HVOS_GUI_WS_VAULT_AIRGAP_OK); zero leaked frames verified
- 2026-12-11: Card 35.4 DONE — docs/HARDWARE.md, docs/BOOK.md Chapter 21, and scripts/gate-35.4.sh passed (zero leaked frames).
- 2026-12-11: Card 36.0 DONE — lock-free per-CPU hv-trace flight recorder, dom0> hv-trace, and scripts/gate-36.0.sh passed (zero leaked frames).
+ 2026-12-11: Card 36.0 DONE — lock-free per-CPU hv-trace flight recorder, dom0> hv-trace, and scripts/gate-36.0.sh passed (zero leaked frames).
+ - 2026-12-11: Card 36.1 DONE — virtio-snd TX ring backpressure fix (service_tx always completes descriptors, drops oldest samples on full ring with trace), fbDOOM ALSA XRUN recovery (EPIPE/ESTRPIPE -> snd_pcm_prepare/resume), gate-36.1.sh PASS (KVM -M q35 -smp 4, 25s sustained fbDOOM), HVOS_FBDOOM_SOAK_OK, zero leaked frames (free=107857 before/after).
