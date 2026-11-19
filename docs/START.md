Read AGENTS.md and docs/PROGRESS.md. Execute ONLY card 2.4 (docs/cards/2.4.md). Read docs/SVM.md first.
Work in this order, running `cargo build -p hvos-kernel --target x86_64-unknown-none --release 2>&1 | tail -30` after each step:
 step 1: svm/vmcb.rs (GuestRegs, SvmVcpu::new). step 2: setup_controls. step 3: setup_guest_flat64.
 step 4: kernel guest.rs and hv.rs wiring. step 5: run the gate.
Write one file at a time. Keep your final report under 15 lines; never repeat text. Never edit gate scripts.
Run cargo fmt --all before committing. Stop after 2.4. If the gate fails 3 times, mark blocked and stop.
