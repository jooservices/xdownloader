#!/usr/bin/env bash
# TypeScript quality gate: api client, strict types, lint, copied blocks, translations, known package faults.
# The steps live in tools/gates/web/, one file per part, so CI can run each part as its own
# parallel job with the same commands. Exit 1 on the first failing part.
set -euo pipefail
cd "$(dirname "$0")/../.."

for part in lint source i18n audit; do
  bash "tools/gates/web/$part.sh"
done

echo "web gate: ok"
