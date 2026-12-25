#!/bin/sh
# Register the native-messaging host, then test whether a confined browser can start it.
# When it cannot, the host prints host.sandbox and the other way (a key of kind extension).
#
# Usage: native-host.sh [extension-id ...]
# XDL_HOST     host program (default: xdownloader-host)
# XDL_SANDBOX  allow | forbid  (default: the host probes this computer)

set -eu

host_bin=${XDL_HOST:-xdownloader-host}
mode=${XDL_SANDBOX:-}

if [ -n "$mode" ]; then
  case $mode in
    allow | forbid) ;;
    *)
      echo "XDL_SANDBOX must be allow or forbid" >&2
      exit 1
      ;;
  esac
fi

"$host_bin" register "$@"

if [ -n "$mode" ]; then
  "$host_bin" sandbox "--$mode"
else
  "$host_bin" sandbox
fi
