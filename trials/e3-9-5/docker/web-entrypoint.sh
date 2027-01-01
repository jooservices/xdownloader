#!/bin/bash
# wait for the keytab that the DC container exports, then run Apache in the foreground
for i in $(seq 1 60); do [ -s /keytabs/http.keytab ] && break; sleep 1; done
. /etc/apache2/envvars
mkdir -p "$APACHE_RUN_DIR" "$APACHE_LOCK_DIR" "$APACHE_LOG_DIR"
exec apache2 -DFOREGROUND
