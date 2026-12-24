#!/usr/bin/env bash
# Coverage gate: every line, function and branch must be run by a test (limit 100%).
# Lines and functions use the stable compiler of rust-toolchain.toml, branches the pinned nightly.
# A generic function or closure is compiled once per test crate and llvm-cov lists every copy.
# coverage-check merges functions by source location (file, start line, start column) and
# branches by (file, start and end of the condition) across all copies: a function or a branch
# side counts as run when ANY copy ran it. One that no copy runs fails and is named file:line.
# The limit applies to production code only: coverage-check measures the files of the workspace
# that have a src folder in their path (*/src/*); tests/ folders, test doubles and the sources
# of other packages are not measured. One rule for all, no per-file ignores.
# Not in the pull-request CI and not a stage of .ai/project.json until the gap list is empty.
# This is a counting fix; the limit stays 100%.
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
