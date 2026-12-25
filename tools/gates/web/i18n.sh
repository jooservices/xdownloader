#!/usr/bin/env bash
# Web gate, part 3 of 4: translations.
# Called by tools/gates/web.sh on a developer machine and as its own job in CI.
set -euo pipefail
cd "$(dirname "$0")/../../.."

echo "== web i18n: every key in vi.json and en.json"
node web/design/i18n/run.ts
