# Shared names of the XDWL-182 trial. Source it; it only sets variables and helpers. No secret is written here:
# every key, password and value is made at run time from /dev/urandom and is never printed.
export XDL_IMAGE=ubuntu:24.04
export XDL_PREFIX=xdl-e3-9-2
export XDL_HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export XDL_WORK="$XDL_HERE/work"          # git-ignored: the binary copy, the compose key file, host data folders
export XDL_BIN="$XDL_WORK/bin"            # mounted read-only into every container at /opt/vt
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/Workspaces/.tmp/rust/rustup}"
export CARGO_HOME="${CARGO_HOME:-$HOME/Workspaces/.tmp/rust/cargo}"

# 64 hexadecimal characters from the system random source (a raw 256-bit key, format only).
newkey() { head -c32 /dev/urandom | od -An -tx1 | tr -d ' \n'; }
# A password-like value: 24 hexadecimal characters, random per run (placeholder).
newpass() { head -c12 /dev/urandom | od -An -tx1 | tr -d ' \n'; }
