Read AGENTS.md and docs/PROGRESS.md. Execute ONLY card 1.8 (docs/cards/1.8.md).
The working tree already has uncommitted, partly written 1.8 code. Do NOT start over.
Known bug: crates/arch-x86_64/src/cpu.rs imports CpuId, which does not exist in core::arch::x86_64.
The card says to use __cpuid and __cpuid_count from core::arch::x86_64 (no extra crate). Fix it that way.
Then build, compare each remaining part of the existing code against the card, fix what differs, and run the gate.
Never edit gate scripts. Run cargo fmt --all before committing.
Stop after 1.8 and report the gate output. If the gate fails 3 times, mark it blocked and stop.
