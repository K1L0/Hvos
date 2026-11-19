Read AGENTS.md and docs/PROGRESS.md. Execute ONLY card 2.5 (docs/cards/2.5.md). Read docs/SVM.md first.
crates/arch-x86_64/src/svm/run.rs already exists and is provided: do not rewrite or reformat it.
Follow the card's three steps in order, building after each. Keep your final report under 15 lines; never repeat text.
Never edit gate scripts. Run cargo fmt --all before committing, but check that run.rs content is unchanged (git diff).
Stop after 2.5. If the gate fails 3 times, mark blocked, include the last 30 lines of target/qemu.log, and stop.
