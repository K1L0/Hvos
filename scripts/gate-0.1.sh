#!/usr/bin/env bash
source "$(dirname "$0")/lib.sh"
for f in Cargo.toml rust-toolchain.toml .cargo/config.toml .gitignore AGENTS.md \
         docs/PROGRESS.md docs/DECISIONS.md docs/ABI.md scripts/lib.sh \
         scripts/host-crates.txt xtask/Cargo.toml xtask/src/main.rs; do
  need_file "$f"
done
need_cmd cargo
git rev-parse --is-inside-work-tree >/dev/null 2>&1 || fail "not a git repo"
cargo metadata --no-deps --format-version 1 >/dev/null 2>&1 || fail "cargo metadata"
cargo build -p xtask 2>&1 | tail -5
cargo xtask --help >/dev/null 2>&1 || fail "cargo xtask alias"
pass "0.1"
