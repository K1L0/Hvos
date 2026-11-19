Read AGENTS.md and docs/PROGRESS.md. Execute ONLY card 2.7 (docs/cards/2.7.md).
Work in this order, building after each step:
 step 1: Cargo features in crates/kernel/Cargo.toml.
 step 2: the ud2 guest payload in guest.rs and its selection in hv.rs (feature selftest-svm-ud).
 step 3: the bad-VMCB case in hv.rs (feature selftest-svm-badvmcb): clear W4_VMRUN right before the first run().
 step 4: Fatal handling in selftest builds: print the message and qemu_exit(0x10); the default build still panics.
 step 5: run the gate.
Keep your final report under 15 lines; never repeat text. Never edit gate scripts.
Run cargo fmt --all before committing. Stop after 2.7. If the gate fails 3 times, mark blocked and stop.
