#!/usr/bin/env bash
# Coverage gate: every line, function and branch must be run by a test (limit 100%).
# Lines and functions use the stable compiler of rust-toolchain.toml, branches the pinned nightly.
# The same file runs on a developer machine and in CI. Exit 1 when a gap exists.
set -euo pipefail
cd "$(dirname "$0")/../.."

NIGHTLY="nightly-2026-12-22"
MIN="${COVERAGE_MIN:-100}"

echo "== 1/3 lines and functions (stable)"
cargo llvm-cov --workspace --locked --lcov --output-path target/lines.lcov

echo "== 2/3 branches ($NIGHTLY)"
cargo "+$NIGHTLY" llvm-cov --workspace --locked --branch --json --output-path target/branches.json

echo "== 3/3 gaps (limit $MIN%)"
cargo run --quiet --locked -p coverage-check -- target/lines.lcov target/branches.json --min "$MIN"

echo "coverage gate: ok"
