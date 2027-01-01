#!/usr/bin/env bash
# Removes every container, volume, network and folder made by the trial (only names that start with xdl-e3-9-2).
set -uo pipefail
. "$(dirname "$0")/env.sh"
docker compose -p "$XDL_PREFIX" down -v >/dev/null 2>&1 || true
docker ps -aq --filter "name=^${XDL_PREFIX}-" | xargs -r docker rm -f >/dev/null
docker volume ls -q --filter "name=^${XDL_PREFIX}-" | xargs -r docker volume rm >/dev/null
[ "${1:-}" = "--images" ] && [ -f "$XDL_WORK/pulled-image" ] && docker rmi "$XDL_IMAGE" >/dev/null
rm -rf "$XDL_WORK"
echo "removed"
