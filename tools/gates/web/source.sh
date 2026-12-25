#!/usr/bin/env bash
# Web gate, part 2 of 4: copied blocks in the web sources. Needs no compiler.
# Called by tools/gates/web.sh on a developer machine and as its own job in CI.
set -euo pipefail
cd "$(dirname "$0")/../../.."

echo "== web source: copied blocks (jscpd, 100 tokens)"
npx jscpd --min-tokens 100 --exit-code --ignore "**/node_modules/**" web
