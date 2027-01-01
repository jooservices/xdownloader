#!/usr/bin/env bash
# Runs every scenario against every candidate and prints one JSON line per run.
# Usage: [BIN_DIR=dir] trials/e3-8-4/run.sh [scenario ...]   (default: all)   Build first: see README.md.
set -u
cd "$(dirname "$0")"
EXT=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) EXT=".exe" ;; esac
BINS="rq boa wasmtime-host wasmi-host"
SCENARIOS="${*:-idle pac bench dnsflood loop regex memhog recursion escape}"
for b in $BINS; do
  for s in $SCENARIOS; do
    "${BIN_DIR:-./target/release}/$b$EXT" "$s"
  done
done
