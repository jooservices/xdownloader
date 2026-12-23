#!/usr/bin/env bash
# TypeScript quality gate: strict types, lint, copied blocks, known package faults.
# The same file runs on a developer machine and in CI. Exit 1 on the first failure.
set -euo pipefail
cd "$(dirname "$0")/../.."

echo "== 1/4 strict types"
npx tsc --build --noEmit

echo "== 2/4 eslint (complexity 10, no warnings)"
npx eslint web --max-warnings 0

echo "== 3/4 copied blocks (jscpd, 100 tokens)"
npx jscpd --min-tokens 100 --exit-code --ignore "**/node_modules/**" web

echo "== 4/4 known faults of packages"
npm audit --audit-level=high

echo "web gate: ok"
