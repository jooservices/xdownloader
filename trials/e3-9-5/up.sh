#!/bin/bash
# Start the test domain: one Samba AD DC container (KDC, LDAP, NTLM web server :8080) and one Apache container
# (Kerberos "Negotiate" on :80). Private docker network without a way out (--internal); nothing is published to the host.
# Usage: trials/e3-9-5/up.sh
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/env.sh"
"$here/down.sh" >/dev/null 2>&1 || true
for t in dc web client; do docker build -q -f "$here/docker/Dockerfile.$t" -t "xdl-e3-9-5/$t:1" "$here/docker" >/dev/null; done
docker network create --internal "$XDL_NET" >/dev/null
docker volume create "$XDL_VOL" >/dev/null
docker run -d --name "$XDL_C_DC" --hostname "$XDL_DC_HOST" --network "$XDL_NET" --network-alias "$XDL_DC_HOST" \
  -v "$XDL_VOL:/keytabs" -e ADMIN_PASS="$XDL_ADMIN_PASS" -e USER_NAME="$XDL_USER" -e USER_PASS="$XDL_PASS" \
  -e SVC_PASS="$XDL_SVC_PASS" -e WEB_HOST="$XDL_WEB_HOST" "$XDL_IMG_DC" >/dev/null
for i in $(seq 1 120); do docker exec "$XDL_C_DC" test -e /keytabs/ready 2>/dev/null && break; sleep 1; done
docker exec "$XDL_C_DC" test -e /keytabs/ready || { docker logs "$XDL_C_DC" | tail -20; echo "DC not ready"; exit 1; }
# web.xdl.test has the service principal HTTP/web.xdl.test; nospn.xdl.test reaches the same server but has NO principal
docker run -d --name "$XDL_C_WEB" --hostname "$XDL_WEB_HOST" --network "$XDL_NET" --network-alias "$XDL_WEB_HOST" \
  --network-alias nospn.xdl.test --network-alias aes.xdl.test -v "$XDL_VOL:/keytabs:ro" "$XDL_IMG_WEB" >/dev/null
for i in $(seq 1 30); do docker exec "$XDL_C_WEB" bash -c 'exec 3<>/dev/tcp/127.0.0.1/80' 2>/dev/null && break; sleep 1; done
echo "domain $XDL_REALM up: dc=$XDL_DC_HOST web=$XDL_WEB_HOST"
