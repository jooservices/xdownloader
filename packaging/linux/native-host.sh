#!/bin/sh
# Install the native-messaging host where ordinary browsers, Snap and Flatpak read it, then test
# whether a confined browser can start the host.
#
# When it cannot, the host prints host.sandbox and the other way: create a key of kind extension
# and paste it. The extension then calls http://127.0.0.1:17480 with Authorization: Bearer.
# That way does not start the engine.
#
# Usage: native-host.sh [extension-id ...]
# XDL_HOST     host program (default: xdownloader-host)
# XDL_SANDBOX  allow | forbid  (default: probe Snap and Flatpak on this computer)

set -eu

host_bin=${XDL_HOST:-xdownloader-host}
home=${HOME:-}

exe_of() {
  if [ -x "$1" ]; then
    printf '%s\n' "$1"
    return 0
  fi
  command -v "$1" 2>/dev/null || true
}

# 0 when the executable is inside the sandbox root.
inside() {
  case "$1" in
    "$2"/*) return 0 ;;
    *) return 1 ;;
  esac
}

# 0 when this Snap is installed and cannot execute the host.
# An empty home must not fall through to /snap, which is the system mount.
snap_blocks() {
  if [ -z "$1" ]; then
    return 1
  fi
  root=$1/snap/$3
  if [ ! -e "$root/current" ]; then
    return 1
  fi
  inside "$2" "$root" && return 1
  return 0
}

# 0 when this Flatpak has a profile and cannot execute the host.
flatpak_blocks() {
  if [ -z "$1" ]; then
    return 1
  fi
  root=$1/.var/app/$3
  if [ ! -d "$root/data" ] && [ ! -d "$root/config" ]; then
    return 1
  fi
  inside "$2" "$root" && return 1
  return 0
}

# 0 when some installed sandbox cannot start the host.
blocks() {
  exe=$(exe_of "$2")
  snap_blocks "$1" "$exe" firefox && return 0
  snap_blocks "$1" "$exe" chromium && return 0
  flatpak_blocks "$1" "$exe" org.mozilla.firefox && return 0
  flatpak_blocks "$1" "$exe" org.chromium.Chromium && return 0
  flatpak_blocks "$1" "$exe" com.google.Chrome && return 0
  flatpak_blocks "$1" "$exe" com.microsoft.Edge && return 0
  return 1
}

mode=${XDL_SANDBOX:-}
if [ -z "$mode" ]; then
  if blocks "$home" "$host_bin"; then
    mode=forbid
  else
    mode=allow
  fi
fi
case $mode in
  allow | forbid) ;;
  *)
    echo "XDL_SANDBOX must be allow or forbid" >&2
    exit 1
    ;;
esac

"$host_bin" register "$@"
"$host_bin" sandbox "--$mode"
