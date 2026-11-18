Read AGENTS.md and docs/PROGRESS.md. Execute cards 1.4, 1.5, 1.6 in order from docs/cards/.
Follow AGENTS.md exactly. Never edit gate scripts or files marked fixed in a card
(crates/mm/tests/frame_alloc.rs, linker.ld, build.rs). Run cargo fmt --all before each commit.
Stop after 1.6 and report the gate output for each. If a gate fails 3 times, mark the task blocked and stop.
