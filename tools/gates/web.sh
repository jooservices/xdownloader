#!/usr/bin/env bash
# TypeScript quality gate: strict types, lint, copied blocks, known package faults.
# The same file runs on a developer machine and in CI. Exit 1 on the first failure.
set -euo pipefail
cd "$(dirname "$0")/../.."

echo "== 1/6 api client is generated from api/openapi.yaml"
node web/api-client/generate.mjs --check

echo "== 2/6 strict types"
npx tsc --build --noEmit

echo "== 3/6 eslint, complexity 10"
npx eslint web --max-warnings 0

echo "== 4/6 copied blocks (jscpd, 100 tokens)"
npx jscpd --min-tokens 100 --exit-code --ignore "**/node_modules/**" web

echo "== 5/6 translations: every key in vi.json and en.json"
node web/design/i18n/run.ts

echo "== 6/6 known faults of packages"
npm audit --audit-level=high

echo "web gate: ok"
