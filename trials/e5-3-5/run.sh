#!/usr/bin/env bash
# XDWL-276 throwaway trial: sign and verify a sample rule file with ed25519 (openssl, ssh-keygen) and minisign (fetched).
# Keys are made in a temp dir and removed at the end. Nothing here is a real key. Usage: trials/e5-3-5/run.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
rules="$here/sample/rules.json"
t() { local s e; s=$(date +%s%N); "$@" >/dev/null 2>&1; local rc=$?; e=$(date +%s%N); echo $(( (e-s)/1000000 )); return $rc; }
avg() { local n=$1; shift; local s e; s=$(date +%s%N); for _ in $(seq "$n"); do "$@" >/dev/null 2>&1; done; e=$(date +%s%N); echo $(( (e-s)/n/1000000 )); }
echo "== rule file =="; wc -c "$rules"; sha256sum "$rules" | cut -c1-16

echo "== 1. openssl $(openssl version | cut -d' ' -f2) ed25519 (raw signature) =="
openssl genpkey -algorithm ed25519 -out "$work/o.key" 2>/dev/null
openssl pkey -in "$work/o.key" -pubout -out "$work/o.pub"
openssl pkeyutl -sign -inkey "$work/o.key" -rawin -in "$rules" -out "$work/o.sig"
openssl pkeyutl -verify -pubin -inkey "$work/o.pub" -rawin -in "$rules" -sigfile "$work/o.sig"
echo "private key file bytes: $(wc -c < "$work/o.key") (PEM); public key file bytes: $(wc -c < "$work/o.pub") (PEM); signature bytes: $(wc -c < "$work/o.sig")"
echo "raw public key bytes: $(openssl pkey -in "$work/o.key" -pubout -outform DER | tail -c 32 | wc -c); base64 of raw public key: $(openssl pkey -in "$work/o.key" -pubout -outform DER | tail -c 32 | base64)"
echo "sign ms (avg of 20): $(avg 20 openssl pkeyutl -sign -inkey "$work/o.key" -rawin -in "$rules" -out "$work/o2.sig")"
echo "verify ms (avg of 20): $(avg 20 openssl pkeyutl -verify -pubin -inkey "$work/o.pub" -rawin -in "$rules" -sigfile "$work/o.sig")"
echo "-- tampered file must fail:"
sed 's/example.com/evil.example/' "$rules" > "$work/bad.json"
if openssl pkeyutl -verify -pubin -inkey "$work/o.pub" -rawin -in "$work/bad.json" -sigfile "$work/o.sig"; then echo "UNEXPECTED: accepted"; else echo "refused (exit $?)"; fi
echo "-- other key must fail:"
openssl genpkey -algorithm ed25519 -out "$work/o-other.key" 2>/dev/null; openssl pkey -in "$work/o-other.key" -pubout -out "$work/o-other.pub"
if openssl pkeyutl -verify -pubin -inkey "$work/o-other.pub" -rawin -in "$rules" -sigfile "$work/o.sig"; then echo "UNEXPECTED: accepted"; else echo "refused"; fi

echo "== 2. ssh-keygen $(ssh -V 2>&1 | cut -d, -f1) -Y sign / verify =="
ssh-keygen -q -t ed25519 -N "" -C trial -f "$work/s"
cp "$rules" "$work/r.json"   # ssh-keygen writes r.json.sig next to the file and asks before it overwrites
ssh-keygen -Y sign -q -f "$work/s" -n xdl-rules "$work/r.json"
printf 'trial %s\n' "$(cut -d' ' -f1,2 "$work/s.pub")" > "$work/allowed"
ssh-keygen -Y verify -f "$work/allowed" -I trial -n xdl-rules -s "$work/r.json.sig" < "$rules"
echo "private key file bytes: $(wc -c < "$work/s"); public key file bytes: $(wc -c < "$work/s.pub"); signature file bytes: $(wc -c < "$work/r.json.sig")"
echo "sign ms (avg of 20): $(avg 20 bash -c 'rm -f "$1.sig"; ssh-keygen -Y sign -q -f "$0" -n xdl-rules "$1"' "$work/s" "$work/r.json")"
echo "verify ms (avg of 20): $(avg 20 bash -c 'ssh-keygen -Y verify -f "$0" -I trial -n xdl-rules -s "$1" < "$2"' "$work/allowed" "$work/r.json.sig" "$rules")"
echo "-- tampered file must fail:"
if ssh-keygen -Y verify -f "$work/allowed" -I trial -n xdl-rules -s "$work/r.json.sig" < "$work/bad.json"; then echo "UNEXPECTED: accepted"; else echo "refused"; fi
echo "-- wrong namespace must fail:"
if ssh-keygen -Y verify -f "$work/allowed" -I trial -n other -s "$work/r.json.sig" < "$rules"; then echo "UNEXPECTED: accepted"; else echo "refused"; fi

echo "== 3. minisign (fetched release, checked with the published key) =="
v=2.0.1; base=https://github.com/jedisct1/minisign/releases/download/$v
mkdir -p "$work/ms" && cd "$work/ms"
curl -sSLO "$base/minisign-$v-linux.tar.gz" && curl -sSLO "$base/minisign-$v-linux.tar.gz.minisig"
tar xzf "minisign-$v-linux.tar.gz"
ms=$(find . -name minisign -type f | head -1); echo "binary: $ms, $(wc -c < "$ms") bytes"
"$ms" -v
"$ms" -Vm "minisign-$v-linux.tar.gz" -P RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3 || echo "release signature check exit $?"
mkdir -p "$work/out"
for mode in ed25519 slh-dsa; do
  flag=""; [ "$mode" = ed25519 ] && flag="-E"
  echo "-- minisign 2.0.1, $mode key (${flag:-default})"
  "$ms" -G -W $flag -p "$work/$mode.pub" -s "$work/$mode.key" >/dev/null
  "$ms" -S -W -m "$rules" -s "$work/$mode.key" -x "$work/$mode.sig" -t "xdl rules sequence 42" >/dev/null
  "$ms" -Vm "$rules" -p "$work/$mode.pub" -x "$work/$mode.sig"
  echo "private key file bytes: $(wc -c < "$work/$mode.key"); public key file bytes: $(wc -c < "$work/$mode.pub"); signature file bytes: $(wc -c < "$work/$mode.sig")"
  echo "public key (base64 line): $(sed -n 2p "$work/$mode.pub")"
  echo "sign ms (avg of 5): $(avg 5 "$ms" -S -W -m "$rules" -s "$work/$mode.key" -x "$work/$mode.sig2")"
  echo "verify ms (avg of 20): $(avg 20 "$ms" -Vm "$rules" -p "$work/$mode.pub" -x "$work/$mode.sig")"
  echo "tampered file:"; if "$ms" -Vm "$work/bad.json" -p "$work/$mode.pub" -x "$work/$mode.sig"; then echo "UNEXPECTED: accepted"; else echo "refused"; fi
  cp "$work/$mode.pub" "$work/$mode.sig" "$work/out/"
done
if [ -n "${XDL_KEEP:-}" ]; then cp "$work/out"/* "$XDL_KEEP"/; fi
