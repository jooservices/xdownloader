#!/usr/bin/env bash
# Gate: every path the code registers is in api/openapi.yaml with the same input, output and errors.
# It names the operation and the field that differ and exits with 1.
# Not checked yet: that every path of the file has code. The module tickets add that check as their
# routes land, because until then the file holds paths that no module has written.
set -euo pipefail
cd "$(dirname "$0")/../.."
exec cargo run --quiet --locked --package xd-api-kit --bin openapi -- check api/openapi.yaml
