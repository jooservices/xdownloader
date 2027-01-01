#!/usr/bin/env bash
# XDWL-276 throwaway trial: verify the signatures of run.sh with the Rust crate minisign-verify 0.3.2.
# Usage: trials/e5-3-5/verify.sh   (needs cargo on PATH; builds in a temp dir, nothing is left behind)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
XDL_KEEP=$work "$here/run.sh" >/dev/null 2>&1 </dev/null
(cd "$here/verify" && CARGO_TARGET_DIR="$work/target" cargo build --release --locked -q)
bin="$work/target/release/xdl-rules-verify-trial"
echo "program bytes: $(wc -c < "$bin")"
for m in ed25519 slh-dsa; do
  echo "== $m"; "$bin" "$work/$m.pub" "$work/$m.sig" "$here/sample/rules.json"
done
