#!/usr/bin/env bash
# Web gate, part 1 of 4: api client, strict types and eslint.
# Called by tools/gates/web.sh on a developer machine and as its own job in CI.
set -euo pipefail
cd "$(dirname "$0")/../../.."

echo "== web lint 1/3: api client is generated from api/openapi.yaml"
node web/api-client/generate.mjs --check

echo "== web lint 2/3: strict types"
npx tsc --build --noEmit

echo "== web lint 3/3: eslint, complexity 10"
npx eslint web --max-warnings 0
