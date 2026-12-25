#!/usr/bin/env bash
# The Rust tests, the same way on a developer machine (stage unit of .ai/project.json) and in CI.
# nextest runs each test as its own process and reports every test by name, with fail-fast off (.config/nextest.toml). It does not run documentation examples, so those follow. There is no time limit (owner rule 2026-12-25).
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo nextest run --workspace --locked
cargo test --doc --workspace --locked
