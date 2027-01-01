#!/usr/bin/env bash
# Licence (default) or advisory check of the dependency tree of each candidate with the deny.toml of
# the product. Usage: licences.sh [licenses|advisories]
# Prints, per candidate, the verdict of cargo deny, the number of errors, and the licences rejected.
set -u
cd "$(dirname "$0")"
KIND="${1:-licenses}"
ALL="trial-rquickjs trial-boa trial-wasmtime trial-wasmi baseline"
for keep in trial-rquickjs trial-boa trial-wasmtime trial-wasmi; do
  ex=""
  for o in $ALL; do [ "$o" != "$keep" ] && ex="$ex --exclude $o"; done
  out=$(cargo deny --manifest-path Cargo.toml $ex --config ../../deny.toml check "$KIND" 2>&1)
  errors=$(printf '%s\n' "$out" | grep -c '^error\[')
  verdict=$(printf '%s\n' "$out" | grep -E "^$KIND (ok|FAILED)" | tail -1)
  echo "$keep: ${verdict:-no verdict line} errors=$errors"
  printf '%s\n' "$out" | grep -A8 '^error\[rejected\]' | grep -oE 'license = "[^"]+"' | sort | uniq -c
done
