#!/bin/bash
# Run every candidate against the test domain (after up.sh and build.sh) and print one line per handshake.
# Usage: trials/e3-9-5/run-matrix.sh            -> full matrix (sign-in with the right password, then with a wrong one)
#        trials/e3-9-5/run-matrix.sh one <bin> <mode> <host> <port> <path>    -> a single measurement
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/env.sh"
B="$here/target/release"
cr() { # cr <password> <shell command in the client container>; the binaries are mounted at /b
  docker run --rm --network "$XDL_NET" -e XDL_USER="$XDL_USER" -e XDL_PASS="$1" -v "$B:/b:ro" "$XDL_IMG_CLIENT" bash -c "$2" 2>&1
}
if [ "${1:-}" = "one" ]; then shift; cr "$XDL_PASS" "echo \"\$XDL_PASS\" | kinit \$XDL_USER@$XDL_REALM >/dev/null 2>&1; /b/$1 $2 $3 $4 $5"; exit $?; fi
N="dc.xdl.test 8080 /ntlm/secret.txt"; K="web.xdl.test 80 /krb/secret.txt"; S="nospn.xdl.test 80 /krb/secret.txt"
KIN='echo "$XDL_PASS" | kinit $XDL_USER@XDL.TEST >/dev/null 2>&1 || echo "kinit failed (no ticket)";'
echo "== 1. right password =="
cr "$XDL_PASS" "/b/sspi-trial ntlm $N; /b/gss-trial ntlm $N; /b/ntlmclient-trial ntlm $N"
cr "$XDL_PASS" "/b/sspi-trial kerberos $K; /b/sspi-trial negotiate $K; /b/gss-trial kerberos-pass $K"
cr "$XDL_PASS" "$KIN /b/gss-trial kerberos $K; /b/cross-trial kerberos $K"
echo "== 2. wrong password (must be refused) =="
cr "wrong-password-1" "/b/sspi-trial ntlm $N; /b/gss-trial ntlm $N; /b/ntlmclient-trial ntlm $N"
cr "wrong-password-1" "/b/sspi-trial kerberos $K; /b/sspi-trial negotiate $K; /b/gss-trial kerberos-pass $K"
cr "wrong-password-1" "$KIN /b/gss-trial kerberos $K; /b/cross-trial kerberos $K"
echo "== 3. server name without a service principal (must be refused) =="
cr "$XDL_PASS" "/b/sspi-trial kerberos $S; /b/gss-trial kerberos-pass $S; $KIN /b/cross-trial kerberos $S"
echo "== 4. service principal whose account allows AES only (no RC4) =="
A="aes.xdl.test 80 /krb/secret.txt"
cr "$XDL_PASS" "/b/sspi-trial kerberos $A; /b/gss-trial kerberos-pass $A"
echo "== 5. no ticket in the cache, no password (single sign-on impossible) =="
cr "$XDL_PASS" "/b/gss-trial kerberos $K; /b/cross-trial kerberos $K"
