#!/usr/bin/env bash
# Rust quality gate: format, clippy, complexity, copied blocks, licences, suppressions.
# The steps live in tools/gates/rust/, one file per part, so CI can run each part as its own
# parallel job with the same commands. Exit 1 on the first failing part.
set -euo pipefail
trap 'echo "rust gate: FAILED" >&2; exit 1' ERR
cd "$(dirname "$0")/../.."

for part in lint deny source; do
  bash "tools/gates/rust/$part.sh"
done

echo "rust gate: ok"
