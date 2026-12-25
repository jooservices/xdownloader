#!/usr/bin/env bash
# Rust gate, part 1 of 3: format, then clippy with the complexity threshold of clippy.toml.
# Called by tools/gates/rust.sh on a developer machine and as its own job in CI.
set -euo pipefail
cd "$(dirname "$0")/../../.."

echo "== rust lint 1/2: format"
cargo fmt --all --check

echo "== rust lint 2/2: clippy and complexity (threshold in clippy.toml)"
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::cognitive_complexity
