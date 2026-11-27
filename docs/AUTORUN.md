# AUTORUN (Batch 3): unattended task loop

Read HANDOFF.md, AGENTS.md, docs/PROGRESS.md, docs/NPT.md and the tail of docs/DECISIONS.md first. All AGENTS.md rules apply.
Nobody is watching. Check yourself, log everything, and stop safely when the rules say so.
Batch 2 is complete and tagged batch2-done. Batch 3 cards are in docs/cards/3.0.md .. 3.6.md.

## Task queue (strict order, one at a time)
3.0, 3.1, 3.2, 3.3, 3.4, 3.5, 3.6   (card = docs/cards/<id>.md, gate = scripts/gate-<id>.sh)
After 3.6 passes: STOP. Do NOT write Batch 4 cards or start any other work.

## Loop for each task
1. Append "START <id> <time>" to docs/RUN_LOG.md. Mark the task `doing` in docs/PROGRESS.md.
2. Read the card completely. Work in the small steps it lists. Build after each step:
   cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -30   (host crates: cargo test -p <crate>)
3. Run `cargo fmt --all`, then the task's gate: bash scripts/gate-<id>.sh 2>&1 | tail -20
4. Gate failed -> attempt +1; append a 3-line diagnosis to RUN_LOG (symptom, hypothesis, change). Max 3 attempts per task.
5. Gate passed -> mark `done` in PROGRESS.md, record decisions/API facts in DECISIONS.md, commit `<id>: <title>`.
6. SELF-CHECK after the commit, ALL must hold:
   a. bash scripts/guard.sh --clean prints PASS
   b. bash scripts/ci.sh 2>&1 | tail -8 either ends with ALL GATES PASSED and PASS: ci, or its FIRST FAILURE names the gate of a
      task that is NOT yet marked done in docs/PROGRESS.md. A first failure at a gate of a task already marked done is a regression: fix it or STOP.
   c. For code that runs a guest: the task's gate passed under KVM (the Batch 3 gates run KVM themselves).
7. Append "DONE <id> <commit> checks: guard=ok ci=ok" to docs/RUN_LOG.md; commit the log with the next task. Then start the next task.

## Stop conditions (stop, write the reason, do not continue)
- 3 failed attempts on one task -> mark `blocked`, log the last 40 lines of the failing log, STOP. Never skip a blocked task.
- A fixed test file looks wrong (the crate cannot satisfy it) -> do NOT edit it: log the exact failing assertion and your reasoning, STOP.
- guard.sh fails, or you believe scripts/*, a fixed test, payloads.rs, linker.ld, build.rs or AGENTS.md must change -> do NOT edit it;
  revert your own change with `git checkout -- <your files>`, log the evidence, STOP.
- An EARLIER gate breaks because of this task's new output (a gate conflict) -> STOP and report; a human edits gates.
- /dev/kvm not readable/writable, or QEMU gives no serial output twice -> STOP and report.
- You notice yourself repeating text or looping -> write your status to RUN_LOG.md and STOP.
- Context nearly full -> write a RESUME note (done, next, exact next command) to RUN_LOG.md and STOP.

- If a task ends up blocked, you MAY continue with a later task in the queue, but ONLY if every task in its `Depends:` line is marked done (a blocked task is not done). If no such task exists, STOP. Never start a task whose dependency is blocked.

## Hard prohibitions
- Exception to every "do not edit scripts/" rule: scripts/host-crates.txt may be edited, ONLY to append the crate line a card tells you to add (guard.sh ignores that one file).
- No `git reset --hard`, `git clean`, `git rebase`, `git commit --amend`, `git push --force`, no deleting tags (esp. handoff-baseline).
- No `rm -rf` outside target/. No sudo. No installing packages. No network downloads.
- Discard your own uncommitted work only with `git checkout -- <specific files you changed in this task>`.
- Do not weaken gates, delete tests, or mark a task done without a passing gate in this session.
- New log lines never contain "UNHANDLED", "KERNEL PANIC" or "[exc] #" (see docs/NPT.md "Log hygiene").

## Final report (when the queue ends or you stop)
Append to docs/RUN_LOG.md, then print the same text (under 25 lines):
  RESULT: <all tasks done | stopped at <id>: <reason>>
  TASKS: <id: done/blocked + commit> ...
  CHECKS: guard, ci first failure, KVM status
  OPEN ISSUES: <anything a human must look at, including untested code such as the CPL!=0 #GP path>
  NEXT: <recommendation>
