Read AGENTS.md and docs/PROGRESS.md. Execute cards 2.0, 2.1, 2.2 in order from docs/cards/.
Read docs/SVM.md before 2.1. Follow AGENTS.md exactly. Never edit gate scripts or files marked fixed in a card
(crates/svm-defs/tests/layout.rs, crates/mm/tests/contig.rs, crates/mm/tests/frame_alloc.rs). Run cargo fmt --all before each commit.
Stop after 2.2 and report the gate output for each. If a gate fails 3 times, mark the task blocked and stop.
