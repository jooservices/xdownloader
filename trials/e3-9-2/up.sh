#!/usr/bin/env bash
# Builds the trial program and gets the image. Nothing is published on the host; no container is started here.
set -euo pipefail
. "$(dirname "$0")/env.sh"
mkdir -p "$XDL_BIN"
export PATH="$RUSTUP_HOME/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH"
(cd "$XDL_HERE/trial" && nice cargo build --release --locked)
install -m 0755 "$XDL_HERE/trial/target/release/vault-trial" "$XDL_BIN/vault-trial"
if ! docker image inspect "$XDL_IMAGE" >/dev/null 2>&1; then
  docker pull -q "$XDL_IMAGE" >/dev/null
  touch "$XDL_WORK/pulled-image"       # down.sh --images removes the image only when we pulled it
fi
echo "ready: $(stat -c %s "$XDL_BIN/vault-trial") bytes, image $XDL_IMAGE"
