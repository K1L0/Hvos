Read AGENTS.md and docs/PROGRESS.md. Execute ONLY card 2.6 (docs/cards/2.6.md). Read docs/SVM.md first.
Work in this order, building after each step:
 step 1: svm/exit.rs with the Action enum and handle_exit for CPUID, VMMCALL and HLT.
 step 2: the error paths (exceptions, shutdown, invalid, unhandled) and advance_rip.
 step 3: the run loop in kernel hv.rs. step 4: run the gate.
Keep your final report under 15 lines; never repeat text. Never edit gate scripts.
Run cargo fmt --all before committing. Stop after 2.6. If the gate fails 3 times, mark blocked and stop.
