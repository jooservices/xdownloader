#!/usr/bin/env bash
# Rust gate, part 3 of 3: copied blocks and suppression attributes in the sources. Needs no compiler.
# Called by tools/gates/rust.sh on a developer machine and as its own job in CI.
set -euo pipefail
cd "$(dirname "$0")/../../.."

echo "== rust source 1/2: copied blocks (jscpd, 100 tokens)"
npx --yes jscpd@5.4.4 --min-tokens 100 --config .jscpd.json engine apps tools

echo "== rust source 2/2: suppression attributes"
if grep -rnE "#!?\[(allow|expect)" engine apps tools --include="*.rs"; then
  echo "error: suppression attribute found (see lines above)" >&2
  exit 1
fi
