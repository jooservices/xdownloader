#!/usr/bin/env bash
# The Rust tests, the same way on a developer machine (stage unit of .ai/project.json) and in CI.
# nextest ends one hung test by name (.config/nextest.toml); it does not run documentation examples, so those follow.
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo nextest run --workspace --locked
cargo test --doc --workspace --locked
