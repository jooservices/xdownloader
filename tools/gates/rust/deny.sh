#!/usr/bin/env bash
# Rust gate, part 2 of 3: licences and known faults of the crates (cargo deny).
# Called by tools/gates/rust.sh on a developer machine and as its own job in CI.
set -euo pipefail
cd "$(dirname "$0")/../../.."

echo "== rust deny: licences and known faults (cargo deny)"
cargo deny --locked check advisories bans licenses sources
