#!/bin/bash
# Build the four trial programs inside the build container (Ubuntu 24.04 + libkrb5-dev + clang).
# The Rust toolchain of this machine is mounted; the build folder is trials/e3-9-5/target (git-ignored).
# Usage: trials/e3-9-5/build.sh            (env RUSTUP_HOME and CARGO_HOME must point at a toolchain)
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/env.sh"
: "${RUSTUP_HOME:?set RUSTUP_HOME}" "${CARGO_HOME:?set CARGO_HOME}"
mkdir -p "$here/target"
docker image inspect "$XDL_IMG_BUILD" >/dev/null 2>&1 || docker build -q -f "$here/docker/Dockerfile.build" -t "$XDL_IMG_BUILD" "$here/docker"
run() { # run <shell command inside the build container>
  docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -e RUSTUP_HOME=/rustup -e CARGO_HOME=/cargo \
    -e CARGO_TARGET_DIR=/out -e PATH=/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    -v "$RUSTUP_HOME:/rustup" -v "$CARGO_HOME:/cargo" -v "$here/trial:/work" -v "$here/target:/out" -w /work \
    "$XDL_IMG_BUILD" bash -c "$1"
}
build() { # build <bin> <feature or empty>
  local t0=$SECONDS
  run "nice cargo build --release --locked --bin $1 ${2:+--features $2}" 2>&1 | tail -3
  echo "built $1 in $((SECONDS-t0)) s: $(stat -c %s "$here/target/release/$1") bytes"
}
build baseline ""
build sspi-trial sspi-lib
build gss-trial gss-lib
build cross-trial cross-lib
build ntlmclient-trial ntlmclient-lib
