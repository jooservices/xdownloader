#!/usr/bin/env bash
# Run every client against the fingerprint server with one recorded-Chrome policy.
# Usage: run-matrix.sh <policy.json>
# Env: TARGET (cargo target dir with the two trial binaries), CI_BIN (folder of the curl-impersonate
# release), RUN (work folder outside the repo, certificates made by server/gen-certs.sh in $RUN/certs),
# CHROME (path of a Chrome/Chromium binary, optional control).
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
: "${TARGET:?}" "${CI_BIN:?}" "${RUN:?}"
policy="${1:?usage: run-matrix.sh <policy.json>}"
port=28643
url="https://localhost:$port/file.bin"
ca="$RUN/certs/ca.pem"
log="$RUN/matrix-$(basename "$policy" .json).jsonl"
rm -f "$log"
python3 -I "$here/server/fingerprint_server.py" --cert "$RUN/certs/server.pem" --key "$RUN/certs/server.key" \
  --port "$port" --log "$log" --policy "$policy" --size 8388608 >"$RUN/server-matrix.out" 2>&1 &
server=$!
trap 'kill $server 2>/dev/null' EXIT
sleep 1
echo "policy: $(basename "$policy")  server file: 8388608 bytes"
step() { # name, command...
  local name="$1"; shift
  local before; before=$(wc -l < "$log" 2>/dev/null || echo 0)
  echo "### $name"; echo "\$ $*"
  local start; start=$(date +%s%N)
  "$@" 2>&1 | head -5 | cut -c1-260
  local code=${PIPESTATUS[0]} end; end=$(date +%s%N)
  echo "exit=$code ms=$(( (end - start) / 1000000 ))"
  sleep 0.5
  python3 -I -c "
import json
rows=[json.loads(l) for l in open('$log')][$before:]
for r in rows: print('server saw: verdict=%s ja4=%s reasons=%s' % (r['verdict'],r['ja4'],r['reasons']))
if not rows: print('server saw: no hello')"
  echo
}
# Counts bytes and the reads that delivered them while the body is still arriving on a pipe.
count_pipe() { python3 -I -c "
import os,sys
reads=total=0
while True:
    b=os.read(0,1<<20)
    if not b: break
    reads+=1; total+=len(b)
print('pipe: reads=%d bytes=%d' % (reads,total))"; }
curl_line() { local bin="$1"; "$bin" -s -m 20 --cacert "$ca" -o /dev/null -w "http=%{http_code} bytes=%{size_download}\n" "$url"; }
curl_pipe() { local bin="$1"; "$bin" -s -m 20 --cacert "$ca" -o - "$url" | count_pipe; }
step "plain curl (system curl)" curl_line curl
step "plain rustls client (reqwest)" "$TARGET/release/plain-trial" "$url" "$ca"
step "wreq 0.16.5 + wreq-util Chrome131" "$TARGET/release/wreq-trial" "$url" "$ca"
step "wreq 0.16.5 + wreq-util Chrome142 (newest profile of wreq-util 0.2.1)" env WREQ_EMULATION=chrome142 "$TARGET/release/wreq-trial" "$url" "$ca"
step "curl-impersonate curl_chrome131" curl_line "$CI_BIN/curl_chrome131"
step "curl-impersonate curl_chrome154" curl_line "$CI_BIN/curl_chrome154"
step "curl-impersonate curl_chrome154, body to a pipe (stream)" curl_pipe "$CI_BIN/curl_chrome154"
if [ -n "${CHROME:-}" ]; then
  step "control: real Chrome (recorded browser, killed after 25 s: dump-dom waits on a binary page)" timeout 25 "$CHROME" \
    --headless=new --no-sandbox --disable-gpu --user-data-dir="$RUN/chrome-matrix" --ignore-certificate-errors --dump-dom "$url"
fi
