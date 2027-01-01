#!/bin/bash
# Remove everything up.sh made (only the objects named in env.sh). With --images: also the images.
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/env.sh"
docker rm -f "$XDL_C_DC" "$XDL_C_WEB" >/dev/null 2>&1 || true
docker network rm "$XDL_NET" >/dev/null 2>&1 || true
docker volume rm "$XDL_VOL" >/dev/null 2>&1 || true
if [ "${1:-}" = "--images" ]; then
  docker rmi "$XDL_IMG_DC" "$XDL_IMG_WEB" "$XDL_IMG_CLIENT" "$XDL_IMG_BUILD" >/dev/null 2>&1 || true
fi
echo "removed"
