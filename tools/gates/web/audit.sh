#!/usr/bin/env bash
# Web gate, part 4 of 4: known faults of the npm packages.
# Called by tools/gates/web.sh on a developer machine and as its own job in CI.
set -euo pipefail
cd "$(dirname "$0")/../../.."

echo "== web audit: known faults of packages"
npm audit --audit-level=high
