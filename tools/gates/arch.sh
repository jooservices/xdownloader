#!/usr/bin/env bash
# Gate: the dependency rules between the crates and the names in the core.
set -euo pipefail
cd "$(dirname "$0")/../.."
exec cargo run --quiet --locked --package xd-arch-check
