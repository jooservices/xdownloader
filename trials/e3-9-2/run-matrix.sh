#!/usr/bin/env bash
# XDWL-182 measurements. `run-matrix.sh` runs all sections; `run-matrix.sh one <section>` runs one.
# Sections: a-where a-readers a-copy a-lost  b-env b-secret b-copy b-lost  c-where c-restart c-lost c-guess  cost
# Every section starts from nothing (it removes its own containers) and prints only codes, modes, counts and lengths.
set -uo pipefail
. "$(dirname "$0")/env.sh"
VT=/opt/vt/vault-trial
ME=1000   # the user the engine runs as in the containers

say() { printf '%s\n' "$*"; }
run() { say "\$ $*"; "$@" 2>&1 | sed 's/^/  /'; }             # echo the command, then its output
# Start a container that only sleeps; the trial program runs in it through `docker exec`.
ctr() { local name="$XDL_PREFIX-$1"; shift
  docker rm -f "$name" >/dev/null 2>&1
  docker run -d --name "$name" --user "$ME:$ME" -v "$XDL_BIN:/opt/vt:ro" "$@" "$XDL_IMAGE" sleep infinity >/dev/null; }
vol() { docker ps -aq --filter "volume=$XDL_PREFIX-$1" | xargs -r docker rm -f >/dev/null   # a volume in use cannot be made new
  docker volume rm -f "$XDL_PREFIX-$1" >/dev/null 2>&1; docker volume create "$XDL_PREFIX-$1" >/dev/null
  docker run --rm -v "$XDL_PREFIX-$1:/v" "$XDL_IMAGE" sh -c "chown $ME:$ME /v && chmod 700 /v"; }
# vt NAME KEYMODE CMD [name]: runs the trial program in the container, the value to store travels in the environment of that one process.
vt() { local c="$XDL_PREFIX-$1"; shift; docker exec -i -e XDL_TRIAL_VALUE="${VALUE:-}" "$c" "$VT" /data "$@"; }
# How many times a text occurs in a command's output (prints a number; the text itself is never printed).
count() { local needle="$1"; shift; "$@" 2>/dev/null | grep -cF -- "$needle"; }
cleanup() { docker ps -aq --filter "name=^$XDL_PREFIX-" | xargs -r docker rm -f >/dev/null
  docker volume ls -q --filter "name=^$XDL_PREFIX-" | xargs -r docker volume rm >/dev/null
  docker compose -p "$XDL_PREFIX" down -v >/dev/null 2>&1; rm -rf "$XDL_WORK/copy" "$XDL_WORK/host"; }

# Copy the data folder of a container to a host folder, then open it in a NEW container with the given key mode.
# Shows what someone with only the copy gets.
copy_open() { local from="$XDL_PREFIX-$1" mode="$2" stdin="${3:-}"
  rm -rf "$XDL_WORK/copy"; mkdir -p "$XDL_WORK/copy"; docker cp "$from:/data" "$XDL_WORK/copy/data" >/dev/null
  chmod -R a+rX "$XDL_WORK/copy"
  say "  copy of the data folder: $(ls "$XDL_WORK/copy/data" | tr '\n' ' ')($(stat -c %s "$XDL_WORK/copy/data/secrets.json") bytes)"
  say "  the value appears in plain text in the copy: $(grep -cF -- "$VALUE" "$XDL_WORK/copy/data/secrets.json") times"
  say "  the entry names appear in plain text: $(grep -o 'site/[a-z]*' "$XDL_WORK/copy/data/secrets.json" | sort -u | tr '\n' ' ')"
  say "  \$ docker run <new container, no key> vault-trial /data $mode get site/a"
  printf '%s' "$stdin" | docker run --rm -i --user "$ME:$ME" -v "$XDL_BIN:/opt/vt:ro" -v "$XDL_WORK/copy/data:/data:ro" \
     -e XDL_TRIAL_VALUE="$VALUE" "$XDL_IMAGE" "$VT" /data "$mode" get site/a 2>&1 | sed 's/^/    /'; }

# ---------------------------------------------------------------- A: a key file outside the data folder
a_start() { vol a-data; vol a-key; VALUE=$(newpass)
  ctr a --mount type=volume,src="$XDL_PREFIX-a-data",dst=/data --mount type=volume,src="$XDL_PREFIX-a-key",dst=/keys
  vt a file:/keys/secrets.key put site/a; }
sec_a_where() { say "== A1. where the key is (first start makes it; the value is stored) =="
  a_start | sed 's/^/  /'
  say "  \$ stat -c '%n mode=%a owner=%u size=%s' /keys/secrets.key /data/secrets.json"
  docker exec "$XDL_PREFIX-a" stat -c '%n mode=%a owner=%u size=%s' /keys/secrets.key /data/secrets.json | sed 's/^/    /'
  say "  the key file holds $(docker exec "$XDL_PREFIX-a" sh -c 'wc -c < /keys/secrets.key') characters, format: 64 hexadecimal"
  say "  the data folder (/data) holds no key file: $(docker exec "$XDL_PREFIX-a" sh -c 'ls /data | tr "\n" " "')"
  K=$(docker exec -u 0 "$XDL_PREFIX-a" cat /keys/secrets.key)
  say "  key value in 'docker inspect' of the container: $(count "$K" docker inspect "$XDL_PREFIX-a") times"
  say "  key value in 'docker logs': $(count "$K" docker logs "$XDL_PREFIX-a") times"; }
sec_a_readers() { say "== A2. who can read the key =="
  a_start >/dev/null
  for u in "$ME" 1001 0; do
    printf '  reading /keys/secrets.key as uid %s: ' "$u"
    docker exec -u "$u" "$XDL_PREFIX-a" sh -c 'head -c1 /keys/secrets.key >/dev/null 2>&1 && echo READABLE || echo refused'; done
  say "  (uid $ME is the engine; uid 0 in the container and root on the host can always read; a process of uid $ME can too)"
  say "  the data file, read as uid 1001: $(docker exec -u 1001 "$XDL_PREFIX-a" sh -c 'head -c1 /data/secrets.json >/dev/null 2>&1 && echo READABLE || echo refused') (the trial makes it mode $(docker exec "$XDL_PREFIX-a" stat -c %a /data/secrets.json); the product would make it 0600)"
  say "  a container that mounts only the data volume sees the key folder as: "
  docker run --rm --user 1001:1001 -v "$XDL_PREFIX-a-data:/data:ro" "$XDL_IMAGE" sh -c 'ls /keys 2>&1 | head -1' | sed 's/^/    /'; }
sec_a_copy() { say "== A3. a copy of the data folder alone =="; a_start >/dev/null
  copy_open a file:/keys/secrets.key; }
sec_a_lost() { say "== A4. the key file is lost =="; a_start >/dev/null
  cp_key=$(docker exec -u 0 "$XDL_PREFIX-a" cat /keys/secrets.key)
  docker exec -u 0 "$XDL_PREFIX-a" rm /keys/secrets.key
  say "  key file deleted. get:";   vt a file:/keys/secrets.key get site/a | sed 's/^/    /'
  say "  put (must not make a new key while data exists):"; VALUE=$(newpass) vt a file:/keys/secrets.key put site/b | sed 's/^/    /'
  say "  key file present again after the attempts: $(docker exec "$XDL_PREFIX-a" sh -c 'test -e /keys/secrets.key && echo yes || echo no')"
  say "  a different random key put in its place (the user made a new one):"
  docker exec -u 0 "$XDL_PREFIX-a" sh -c "printf %s $(newkey) > /keys/secrets.key && chown $ME /keys/secrets.key"
  vt a file:/keys/secrets.key get site/a | sed 's/^/    /'
  say "  the old key restored from a backup of the user:"
  docker exec -u 0 "$XDL_PREFIX-a" sh -c "printf %s $cp_key > /keys/secrets.key"
  vt a file:/keys/secrets.key get site/a | sed 's/^/    /'
  say "  reset: delete secrets.json, then a new key and a new password are accepted:"
  docker exec -u 0 "$XDL_PREFIX-a" sh -c 'rm /data/secrets.json /keys/secrets.key'
  VALUE=$(newpass) vt a file:/keys/secrets.key put site/a | sed 's/^/    /'; }

# ---------------------------------------------------------------- B: a key from an environment variable or a Docker secret
b_env_start() { vol b-data; KEY=$(newkey); VALUE=$(newpass)
  ctr b-env --mount type=volume,src="$XDL_PREFIX-b-data",dst=/data -e XDL_SECRETS_KEY="$KEY"
  docker exec -i -e XDL_TRIAL_VALUE="$VALUE" "$XDL_PREFIX-b-env" "$VT" /data env:XDL_SECRETS_KEY put site/a; }
sec_b_env() { say "== B1. key in an environment variable =="; b_env_start >"$XDL_WORK/out"; sed 's/^/  /' "$XDL_WORK/out"
  c="$XDL_PREFIX-b-env"
  say "  key value in 'docker inspect' of the container: $(count "$KEY" docker inspect "$c") times"
  say "  key value in 'docker exec <c> cat /proc/1/environ' (uid $ME): $(count "$KEY" docker exec "$c" sh -c 'tr "\0" "\n" < /proc/1/environ') times"
  say "  same as uid 1001 (another user in the container): $(docker exec -u 1001 "$c" sh -c 'cat /proc/1/environ >/dev/null 2>&1 && echo READABLE || echo refused')"
  say "  key value on the host, in the process list ('ps eww' shows the environment of every process of this user; the engine's process here is 'sleep infinity'):"
  say "    host 'ps eww' lines with the value: $(ps eww -e 2>/dev/null | grep -cF -f <(printf %s "$KEY"))"
  say "  a program the engine starts inherits the variable (a child shell): $(count "$KEY" docker exec "$c" sh -c 'env')  <- line in 'env' of a child"
  say "  key value in the data folder: $(count "$KEY" docker exec "$c" sh -c 'cat /data/secrets.json') times"; }
sec_b_secret() { say "== B2. key as a Docker secret (Compose file secret, mounted at /run/secrets) =="
  cleanup; mkdir -p "$XDL_WORK/host/data"; chmod 755 "$XDL_WORK/host/data"; KEY=$(newkey); VALUE=$(newpass)
  printf %s "$KEY" > "$XDL_WORK/host/xdl_secrets_key"; chmod 600 "$XDL_WORK/host/xdl_secrets_key"
  export XDL_BIN XDL_DATA="$XDL_WORK/host/data" XDL_KEYFILE="$XDL_WORK/host/xdl_secrets_key"
  c=$(docker compose -f "$XDL_HERE/compose.yaml" -p "$XDL_PREFIX" up -d 2>&1 | tail -1); docker compose -p "$XDL_PREFIX" ps --format '{{.Name}} {{.State}}' | sed 's/^/  /'
  n=$(docker compose -p "$XDL_PREFIX" ps -q engine); docker rename "$n" "$XDL_PREFIX-b-secret" 2>/dev/null; c="$XDL_PREFIX-b-secret"
  docker exec -i -e XDL_TRIAL_VALUE="$VALUE" "$c" "$VT" /data file:/run/secrets/xdl_secrets_key put site/a | sed 's/^/  /'
  say "  \$ stat -c '%n mode=%a owner=%u' /run/secrets/* (host file was made mode 600; the compose file asks uid/gid/mode 1000/1000/0400)"
  docker exec "$c" sh -c "stat -c '%n mode=%a owner=%u' /run/secrets/*" | sed 's/^/    /'
  chmod 644 "$XDL_WORK/host/xdl_secrets_key"; say "  host file changed to mode 644, the mode seen in the container at once: $(docker exec "$c" stat -c %a /run/secrets/xdl_secrets_key)"
  say "  reading it as uid 1001 now: $(docker exec -u 1001 "$c" sh -c 'head -c1 /run/secrets/xdl_secrets_key >/dev/null 2>&1 && echo READABLE || echo refused')"; chmod 600 "$XDL_WORK/host/xdl_secrets_key"
  docker exec "$c" sh -c "mount | grep -c ' /run/secrets/' " | sed 's/^/  mounts under \/run\/secrets: /'
  say "  key value in 'docker inspect' of the container: $(count "$KEY" docker inspect "$c") times"
  say "  key value in /proc/1/environ: $(count "$KEY" docker exec "$c" sh -c 'tr "\0" "\n" < /proc/1/environ') times"
  for u in "$ME" 1001 0; do printf '  reading the secret as uid %s: ' "$u"
    docker exec -u "$u" "$c" sh -c 'head -c1 /run/secrets/xdl_secrets_key >/dev/null 2>&1 && echo READABLE || echo refused'; done
  say "  'docker inspect' mount entry of the secret: $(docker inspect "$c" --format '{{range .Mounts}}{{if eq .Destination "/run/secrets/xdl_secrets_key"}}type={{.Type}} rw={{.RW}}{{end}}{{end}}')"
  say "  the secret was also usable by the engine with the value of the host file; data written: $(stat -c %s "$XDL_WORK/host/data/secrets.json") bytes on the host folder"; }
sec_b_copy() { say "== B3. a copy of the data folder alone =="; b_env_start >/dev/null
  copy_open b-env env:XDL_SECRETS_KEY; }
sec_b_lost() { say "== B4. the variable or the secret is lost =="; b_env_start >/dev/null; c="$XDL_PREFIX-b-env"
  say "  variable not set:"; docker exec -e XDL_TRIAL_VALUE="" "$c" sh -c "env -u XDL_SECRETS_KEY $VT /data env:XDL_SECRETS_KEY get site/a" | sed 's/^/    /'
  say "  variable holds another random key (the compose file was changed):"
  docker exec -e XDL_SECRETS_KEY="$(newkey)" "$c" "$VT" /data env:XDL_SECRETS_KEY get site/a | sed 's/^/    /'
  say "  variable holds text that is not a key:"; docker exec -e XDL_SECRETS_KEY=not-a-key "$c" "$VT" /data env:XDL_SECRETS_KEY get site/a | sed 's/^/    /'
  say "  right value again (kept in the compose file, a password manager or a backup of the host):"
  docker exec -e XDL_TRIAL_VALUE="$VALUE" "$c" "$VT" /data env:XDL_SECRETS_KEY get site/a | sed 's/^/    /'
  say "  a secret file missing while data exists (the mount forgotten):"
  docker exec "$c" "$VT" /data file:/run/secrets/xdl_secrets_key get site/a | sed 's/^/    /'; }

# ---------------------------------------------------------------- C: a password typed at start
c_start() { vol c-data; PASS=$(newpass); VALUE=$(newpass)
  ctr c --mount type=volume,src="$XDL_PREFIX-c-data",dst=/data
  printf '%s\n' "$PASS" | vt c stdin put site/a; }
sec_c_where() { say "== C1. the password typed at start =="; c_start >"$XDL_WORK/out"; sed 's/^/  /' "$XDL_WORK/out"; c="$XDL_PREFIX-c"
  say "  the data folder holds: $(docker exec "$c" sh -c 'ls /data | tr "\n" " "')  (salt and Argon2id settings are in secrets.json; no key file)"
  say "  password in 'docker inspect': $(count "$PASS" docker inspect "$c") times; in 'docker logs': $(count "$PASS" docker logs "$c") times"
  say "  password in /proc/1/environ: $(count "$PASS" docker exec "$c" sh -c 'tr "\0" "\n" < /proc/1/environ') times; in /proc/1/cmdline: $(count "$PASS" docker exec "$c" sh -c 'tr "\0" "\n" < /proc/1/cmdline') times"
  say "  (it travels on the standard input of the process that asks; it is in the memory of that process while it runs; memory was not read in this trial)"
  say "  kdf settings stored beside the data: $(docker exec "$c" sh -c 'grep -o "\"kdf\":{[^}]*}" /data/secrets.json')"; }
sec_c_restart() { say "== C2. the engine restarts (a reboot of the NAS, 'restart: unless-stopped') =="; c_start >/dev/null; c="$XDL_PREFIX-c"
  say "  with the password typed again:"; printf '%s\n' "$PASS" | vt c stdin get site/a | sed 's/^/    /'
  docker restart "$c" >/dev/null; say "  container restarted by the system, nobody types (standard input is empty):"
  vt c stdin get site/a </dev/null | sed 's/^/    /'; }
sec_c_lost() { say "== C3. the password is forgotten =="; c_start >/dev/null
  say "  a wrong password:"; printf '%s\n' "$(newpass)" | vt c stdin get site/a | sed 's/^/    /'
  say "  an empty password:"; printf '\n' | vt c stdin get site/a | sed 's/^/    /'
  say "  reset: delete secrets.json, then a new password is accepted:"
  docker exec "$XDL_PREFIX-c" rm /data/secrets.json; printf '%s\n' "$(newpass)" | VALUE=$(newpass) vt c stdin put site/a | sed 's/^/    /'; }
sec_c_guess() { say "== C4. guessing the password from a copy of the data folder (one core) =="; c_start >/dev/null; c="$XDL_PREFIX-c"
  n=40; start=$(date +%s.%N)
  docker exec "$c" sh -c "for i in \$(seq 1 $n); do echo guess\$i | $VT /data stdin open >/dev/null; done"
  end=$(date +%s.%N); say "  $n wrong guesses, one new process each, inside the container: $(awk -v s="$start" -v e="$end" -v n=$n 'BEGIN{printf "%.1f guesses per second", n/(e-s)}')"
  say "  key_ms printed by one guess (Argon2id 19 MiB, 2 passes, 1 lane): $(printf 'x\n' | docker exec -i "$c" "$VT" /data stdin open | grep -o 'key_ms=[0-9]*')"; }

# ---------------------------------------------------------------- the cost of the key derivation
sec_cost() { say "== COST. time to get the key, 5 runs each =="; vol a-data; vol a-key; ctr a --mount type=volume,src="$XDL_PREFIX-a-data",dst=/data --mount type=volume,src="$XDL_PREFIX-a-key",dst=/keys
  K=$(newkey); VALUE=$(newpass); vt a file:/keys/secrets.key put site/a >/dev/null
  for i in 1 2 3 4 5; do printf '  raw key from a file (A, B): '; vt a file:/keys/secrets.key open | grep -o 'key_ms=[0-9]*'; done
  docker exec "$XDL_PREFIX-a" rm /data/secrets.json
  printf '%s\n' "$(newpass)" | vt a stdin put site/a >/dev/null
  for i in 1 2 3 4 5; do printf '  password with Argon2id (C, wrong password, so it fails after the key): '; printf 'x\n' | vt a stdin open | grep -o 'key_ms=[0-9]*'; done; }

all="a-where a-readers a-copy a-lost b-env b-secret b-copy b-lost c-where c-restart c-lost c-guess cost"
if [ "${1:-}" = "one" ]; then list="${2:?section}"; else list="$all"; fi
for s in $list; do "sec_${s//-/_}"; say; done
cleanup
