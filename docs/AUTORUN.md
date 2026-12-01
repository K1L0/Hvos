# AUTORUN (Batch 11): task rules

Batch 10 is complete (tag batch10-done). Batch 11 cards are docs/cards/11.0.md .. 11.5.md; reference: docs/VLAPIC_MSR.md, docs/LINUX_GUEST.md, docs/VIRTIO.md, docs/VIRQ.md, docs/CHAN.md, docs/DOM0.md, docs/ABI.md, docs/NPT.md.
One task per session (the human starts each). All AGENTS.md rules apply. Queue order: 11.0, 11.1, 11.2, 11.3, 11.4, 11.5.

## Loop for the task you were given
1. Append "START <id> <time>" to docs/RUN_LOG.md. Mark the task `doing` in docs/PROGRESS.md.
2. Read the card completely. Work in the small steps it lists; build after each step:
   cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -30   (host crates: cargo test -p <crate>)
3. Run `cargo fmt --all`, then the task's gate: bash scripts/gate-<id>.sh 2>&1 | tail -20
4. Gate failed -> attempt +1; append a 3-line diagnosis to RUN_LOG (symptom, hypothesis, change). Respect the attempt limit you were given.
5. Gate passed -> mark `done` in PROGRESS.md, record decisions in DECISIONS.md, append the DONE line to RUN_LOG.md, THEN commit
   "<id>: <title>" so the tree is clean afterwards. Then run `bash scripts/guard.sh --clean` (must print PASS).

## Stop conditions (stop, write RESULT to docs/RUN_LOG.md, do not continue)
- Attempt limit reached -> mark `blocked`, log the last 40 lines of the failing log.
- A fixed test looks wrong -> do NOT edit it: log the exact failing assertion and your reasoning.
- guard.sh fails, or you believe scripts/*, a fixed test, payloads.rs, linker.ld, build.rs or AGENTS.md must change -> do NOT edit it;
  revert your own change with `git checkout -- <your files>`, log the evidence.
- An EARLIER gate breaks because of this task's new output -> stop and report; a human edits gates.
- /dev/kvm not readable/writable, or QEMU gives no serial output twice.
- You notice yourself repeating text or looping.

## Hard prohibitions
- Exception to every "do not edit scripts/" rule: scripts/host-crates.txt may be edited, ONLY to append the crate line a card says to add.
- No `git reset --hard`, `git clean`, `git rebase`, `git commit --amend`, `git push --force`, no deleting tags (esp. handoff-baseline).
- No `rm -rf` outside target/. No sudo. No installing packages. No network downloads.
- Discard your own uncommitted work only with `git checkout -- <specific files you changed in this task>`.
- Never weaken gates, delete tests, or mark a task done without a passing gate in this session.
- New log lines never contain "UNHANDLED", "KERNEL PANIC" or "[exc] #".

## Final report (under 15 lines)
  RESULT: <task done | stopped: reason>   COMMIT: <hash>   CHECKS: gate, guard   OPEN ISSUES: <...>   NEXT: <...>
