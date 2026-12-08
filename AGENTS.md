# AGENTS.md - rules for every session

## Start of session (always)

1. Read docs/PROGRESS.md, docs/DECISIONS.md, docs/ABI.md.
2. Pick the first task marked `todo` whose dependencies are `done`. Mark it `doing`.
3. If docs/cards/<ID>.md exists, read it. Work on that task only.

## Doing a task

* Edit only files listed in the task's Files line. Need another file? Add a line to
docs/DECISIONS.md first, then proceed.
* NEVER edit anything under scripts/gate-\*.sh, scripts/lib.sh, scripts/gate-all.sh, scripts/ci.sh.
Gates are fixed. If a gate seems wrong, mark the task blocked and explain.
* Run the gate: `bash scripts/gate-<ID>.sh`. It must exit 0.
* Never mark `done` until the gate exits 0 in this session.

## Finishing a task

1. Update docs/PROGRESS.md (status + one-line note).
2. `git add -A \&\& git commit -m "<ID>: <title>"`
3. Stop and report: task ID, gate result, files changed.

## Limits

* 3 failed attempts at the same gate: STOP. Write to docs/PROGRESS.md: symptom, what you tried,
last 40 log lines. Mark the task `blocked`.

## Context hygiene (context is limited - follow strictly)

* Never `cat` a file over 300 lines. Use head, `sed -n 'A,Bp'`, grep -n.
* Always trim tool output: `cargo build 2>\&1 | tail -40`.
* Notes in docs/ keep max 40 lines of log. Never paste full logs.
* If most of your context is used, write state to docs/PROGRESS.md and stop.

## Code rules

* Every `unsafe` block has a `// SAFETY:` comment.
* API names in snippets may be outdated. Check the real crate source in \~/.cargo/registry/src/\*/
and record the real API in docs/DECISIONS.md.
* Pure logic goes in host-testable crates with unit tests; add the crate to scripts/host-crates.txt.

## Before every commit

* Run `cargo fmt --all` first. CI fails on unformatted code.

