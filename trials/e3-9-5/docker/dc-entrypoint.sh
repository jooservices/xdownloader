#!/bin/bash
# Provision a Samba AD DC with throwaway users, export the HTTP keytab, start Samba and the NTLM web server.
set -euo pipefail
: "${REALM:=XDL.TEST}" "${DOMAIN:=XDL}" "${ADMIN_PASS:?}" "${USER_NAME:?}" "${USER_PASS:?}" "${SVC_PASS:?}" "${WEB_HOST:?}"
rm -f /etc/samba/smb.conf /keytabs/ready
samba-tool domain provision --realm="$REALM" --domain="$DOMAIN" --adminpass="$ADMIN_PASS" \
  --server-role=dc --dns-backend=SAMBA_INTERNAL --use-rfc2307 \
  --option="dns forwarder = none" --option="xattr_tdb:file = /var/lib/samba/xattr.tdb" \
  --option="posix:eadb = /var/lib/samba/eadb.tdb" >/tmp/provision.log 2>&1 || { cat /tmp/provision.log; exit 1; }
cp /opt/trial/krb5.conf /etc/krb5.conf   # fixed KDC name: the docker DNS has no SRV records
samba-tool domain passwordsettings set --complexity=off --min-pwd-length=1 --max-pwd-age=0 >/dev/null
samba-tool user create "$USER_NAME" "$USER_PASS" --given-name=Alice >/dev/null
samba-tool user create svc-web "$SVC_PASS" >/dev/null
samba-tool spn add "HTTP/$WEB_HOST" svc-web
# AES and RC4 keys for the service account (Samba exports only what the account declares)
ldbmodify -H /var/lib/samba/private/sam.ldb --option="dsdb:schema update allowed=true" >/dev/null <<LDIF
dn: CN=svc-web,CN=Users,DC=xdl,DC=test
changetype: modify
replace: msDS-SupportedEncryptionTypes
msDS-SupportedEncryptionTypes: 28
LDIF
samba-tool user setpassword svc-web --newpassword="$SVC_PASS" >/dev/null
samba-tool domain exportkeytab /keytabs/http.keytab --principal="HTTP/$WEB_HOST"
# second service account whose tickets may only use AES (modern domains switch RC4 off)
samba-tool user create svc-aes "$SVC_PASS" >/dev/null
samba-tool spn add "HTTP/aes.xdl.test" svc-aes
ldbmodify -H /var/lib/samba/private/sam.ldb >/dev/null <<LDIF
dn: CN=svc-aes,CN=Users,DC=xdl,DC=test
changetype: modify
replace: msDS-SupportedEncryptionTypes
msDS-SupportedEncryptionTypes: 24
LDIF
samba-tool user setpassword svc-aes --newpassword="$SVC_PASS" >/dev/null
samba-tool domain exportkeytab /keytabs/http.keytab --principal="HTTP/aes.xdl.test"
chmod 644 /keytabs/http.keytab
samba -i --debug-stdout -d 1 &
SAMBA_PID=$!
for i in $(seq 1 60); do
  if smbclient -L localhost -U "$USER_NAME%$USER_PASS" >/dev/null 2>&1; then break; fi
  sleep 1
done
python3 /opt/trial/ntlm_http.py 8080 &
touch /keytabs/ready
echo "dc ready"
wait "$SAMBA_PID"
