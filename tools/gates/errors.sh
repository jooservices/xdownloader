#!/usr/bin/env bash
# Gate: every error code the Rust sources build is listed in api/errors.toml, and every code of
# api/errors.toml has an entry in the web catalogue (web/design/errors/codes.ts) and the other way round.
# Test code (tests/ folders and everything after #[cfg(test)]) is not scanned. It prints each code
# that lacks a place and exits with 1.
set -euo pipefail
cd "$(dirname "$0")/../.."

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

grep -oE '^\["[^"]+"\]' api/errors.toml | tr -d '[]"\r' | sort -u > "$work/toml"
awk '/^export const CODES/ { on = 1; next } /^\] as const/ { on = 0 } on' web/design/errors/codes.ts |
  tr -d ' \r",' | sort -u > "$work/web"

find engine apps -name '*.rs' -not -path '*/tests/*' -not -path '*/target/*' -print0 |
  xargs -0 awk '
    FNR == 1 { skip = 0 }
    /#\[cfg\(test\)\]/ { skip = 1 }
    !skip { print }
  ' |
  grep -oE 'Failure::new\(\s*"[^"]+"' | sed -E 's/.*"([^"]+)"/\1/' | sort -u > "$work/rust" || true

status=0
report() {
  while IFS= read -r code; do
    echo "errors: $code $1"
    status=1
  done
}
report "is built in the Rust sources but is not in api/errors.toml" < <(comm -23 "$work/rust" "$work/toml")
report "is in api/errors.toml but has no entry in web/design/errors/codes.ts" < <(comm -23 "$work/toml" "$work/web")
report "is in web/design/errors/codes.ts but not in api/errors.toml" < <(comm -13 "$work/toml" "$work/web")
exit "$status"
