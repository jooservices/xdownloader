#!/usr/bin/env bash
# Rust quality gate: format, clippy, complexity, copied blocks, licences, suppressions.
# Runs the same way on a developer machine and in CI. Exit 1 on the first failing step.
set -euo pipefail
trap 'echo "rust gate: FAILED" >&2; exit 1' ERR
cd "$(dirname "$0")/../.."

echo "== 1/5 format"
cargo fmt --all --check

echo "== 2/5 clippy and complexity (threshold in clippy.toml)"
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::cognitive_complexity

echo "== 3/5 copied blocks (jscpd, 100 tokens)"
npx --yes jscpd@5.4.4 --min-tokens 100 --config .jscpd.json engine apps tools

echo "== 4/5 licences and known faults (cargo deny)"
cargo deny --locked check advisories bans licenses sources

echo "== 5/5 suppression attributes"
if grep -rnE '#!?\[(allow|expect)' engine apps tools --include='*.rs'; then
  echo "error: suppression attribute found (see lines above)" >&2
  exit 1
fi

echo "rust gate: ok"
