# AUTORUN: unattended task loop

Read HANDOFF.md, AGENTS.md, docs/PROGRESS.md, tail of docs/DECISIONS.md first. All AGENTS.md rules apply.
Nobody is watching. Check yourself, log everything, and stop safely when the rules say so.

## Task queue (strict order, one at a time)
1. 2.7  Finish: apply svm_defs::normalize_exit_code at EVERY read of OFF_EXIT_CODE outside tests (see HANDOFF.md section 4).
        Add the helper to crates/svm-defs/src/lib.rs (allowed: it does not touch tests/). Never edit tests/layout.rs.
2. 2.8  docs/cards/2.8.md
3. 2.9  docs/cards/2.9.md
After 2.9 passes: STOP. Do NOT write Batch 3 cards, do NOT start any other work.

## Loop for each task
1. Append "START <id> <time>" to docs/RUN_LOG.md. Mark the task `doing` in docs/PROGRESS.md.
2. Do the work in small steps. Build after each: cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -30
3. Run `cargo fmt --all`, then the task's gate: bash scripts/gate-<id>.sh 2>&1 | tail -15
4. Gate failed -> attempt counter +1. Append a 3-line diagnosis to RUN_LOG (symptom, hypothesis, change). Max 3 attempts per task.
5. Gate passed -> mark `done` in PROGRESS.md, add any decision to DECISIONS.md, commit `<id>: <title>`.
6. SELF-CHECK after the commit, all must hold:
   a. bash scripts/guard.sh --clean   prints PASS (protected files unchanged, tree clean, no stray qemu)
   b. bash scripts/ci.sh 2>&1 | tail -6   the FIRST FAILURE is the next task's gate (after 2.7: gate-2.8; after 2.8: gate-2.9);
      after 2.9 it must print ALL GATES PASSED and PASS: ci
   c. For anything touching SVM code: the gate (or a manual test-qemu with --kvm) passed under KVM as well as plain QEMU.
7. Append "DONE <id> <commit hash> checks: guard=ok ci=ok kvm=<ok|n/a>" to docs/RUN_LOG.md, commit the log with the next task.
8. Only then start the next task. If any self-check fails, fix it (counts as an attempt) or STOP.

## Stop conditions (stop, write the reason, do not continue)
- 3 failed attempts on one task -> mark `blocked` in PROGRESS.md, log the last 40 lines of the failing log, STOP. Never skip a blocked task.
- guard.sh fails or you believe a gate, scripts/*, a fixed test, linker.ld, build.rs or AGENTS.md must change -> do NOT edit it;
  revert your own change with `git checkout -- <your files>`, log the evidence, STOP.
- A gate conflict (an earlier gate fails because of a later card's intended output change) -> STOP and report; a human edits gates.
- /dev/kvm not readable/writable, or QEMU hangs twice with no serial output -> STOP and report.
- You notice yourself repeating text or looping -> write your status to RUN_LOG.md and STOP.
- Context nearly full -> write a RESUME note (what is done, what is next, exact next command) to RUN_LOG.md and STOP.

## Hard prohibitions
- No `git reset --hard`, `git clean`, `git rebase`, `git commit --amend`, `git push --force`, no deleting tags (esp. handoff-baseline).
- No `rm -rf` anywhere except under target/. No sudo. No installing packages. No network downloads.
- Discard your own uncommitted work only with `git checkout -- <specific files you changed this task>`.
- Do not weaken gates, delete tests, or mark a task done without a passing gate in this session.

## Final report (write when the queue ends or you stop)
Append to docs/RUN_LOG.md, then print the same text:
  RESULT: <all tasks done | stopped at <id>: <reason>>
  TASKS: <id: done/blocked + commit> ...
  CHECKS: guard, ci first failure, KVM status
  OPEN ISSUES: <anything a human must look at>
  NEXT: <what you recommend>
Keep it under 25 lines.
