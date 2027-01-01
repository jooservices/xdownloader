# Keep stored passwords on a NAS or in Docker

On a desktop, xDownloader keeps saved passwords (site logins, S3 credentials,
notification tokens) in the secret store of the operating system (Credential
Manager, Keychain, Secret Service). A NAS or a container has no system secret
store, so xDownloader protects passwords in an encrypted file (`secrets.bin`
inside `XDOWNLOADER_HOME`) unlocked by a separate key file outside the home
folder.

A copy of the data folder alone (a leaked backup, an accidentally opened NAS
share, or a synced folder) contains no password in plain text and cannot be
opened without the key file.

## Where the key lives

Set the environment variable `XDOWNLOADER_SECRETS_KEY_FILE` to the path of a
file **outside** `XDOWNLOADER_HOME`:

- The key file holds 64 hexadecimal characters (32 random bytes). Surrounding
  white space is ignored and upper or lower case is accepted; xDownloader writes
  lower case with no trailing new line.
- On Unix the key file and `secrets.bin` must be readable only by the user
  running xDownloader (mode `0600`). On Windows their access list has only the
  current user.
- If `XDOWNLOADER_SECRETS_KEY_FILE` points inside `XDOWNLOADER_HOME` or any
  sub-folder of it, xDownloader refuses every secret call with `secrets.denied`
  and writes nothing.
- If `XDOWNLOADER_SECRETS_KEY_FILE` is unset or empty, xDownloader uses the
  system secret store (which answers `secrets.locked` on a headless Linux host).

When saving the first password with no key file and no `secrets.bin` yet, and
the folder of the key file already exists, xDownloader creates the key file with
mode `0600`. If the folder does not exist (for example, an unmounted volume),
xDownloader answers `secrets.locked` and does not create the folder or the key.

## Why a key in an environment variable is not supported

Passing the key value itself in an environment variable (such as
`-e XDOWNLOADER_SECRETS_KEY=...`) is **not supported**. An environment variable
stays in the container configuration and process environment, so `docker inspect`,
`/proc/<pid>/environ`, `ps eww`, and child processes started by the engine all
see the key. Always supply the key as a file outside the data folder.

## Docker Compose example (file secret)

Create the key file on the host with mode `0600` (not inside the data volume):

```sh
umask 077
od -An -tx1 -N32 /dev/urandom | tr -d ' \n' > /srv/xdownloader-keys/secrets.key
chmod 600 /srv/xdownloader-keys/secrets.key
```

Mount it as a Compose file secret and point `XDOWNLOADER_SECRETS_KEY_FILE` at
`/run/secrets/xdl_secrets_key`:

```yaml
services:
  xdownloader:
    image: ghcr.io/jooservices/xdownloader:latest
    restart: unless-stopped
    user: "1000:1000"
    environment:
      XDOWNLOADER_HOME: /data
      XDOWNLOADER_SECRETS_KEY_FILE: /run/secrets/xdl_secrets_key
    volumes:
      - xdl_data:/data
      - /srv/downloads:/downloads
    secrets:
      - xdl_secrets_key

volumes:
  xdl_data:

secrets:
  xdl_secrets_key:
    file: /srv/xdownloader-keys/secrets.key
```

Important: a Docker Compose file secret is a bind mount of the host file, so the
container sees the owner and file mode of the host file. Keep the host file
owned by the container user (`1000:1000` above) and mode `0600` (never `0644`).

## NAS example (separate key folder)

Keep the key in a local folder that is **not** on the shared data volume and is
**not** exported over SMB/NFS:

```sh
install -d -m 700 /var/lib/xdownloader-key
export XDOWNLOADER_HOME=/volume1/xdownloader/data
export XDOWNLOADER_SECRETS_KEY_FILE=/var/lib/xdownloader-key/secrets.key
xdownloader
```

On the first saved password, xDownloader creates
`/var/lib/xdownloader-key/secrets.key` (mode `0600`) and
`/volume1/xdownloader/data/secrets.bin` (mode `0600`). After a reboot or power
cut, xDownloader starts and opens saved passwords automatically without anyone
typing a passphrase.

## Back up the key file

Back up the key file, **not into the same backup as the data**. Store the key in
a password manager or an offline backup separate from `XDOWNLOADER_HOME` and
`backups/`. If the key and `secrets.bin` end up in the same backup archive,
anyone who gets that archive can decrypt the passwords.

## What happens when the key is lost or wrong

xDownloader always starts even when the key file is missing or wrong. Downloads
and settings that need no password keep working; only actions that read or save
a password return `secrets.locked` or `secrets.denied` (HTTP `503`).
xDownloader never creates a new key beside an existing `secrets.bin`.

| Situation | What the engine shows | Can the passwords be recovered? | What the user does |
| --- | --- | --- | --- |
| The key file is deleted or its folder is not mounted while `secrets.bin` exists | `secrets.locked` (HTTP `503`); no new key is made | **Yes, if you have a backup of the key file.** **No otherwise**: the key is 256 random bits and cannot be reconstructed. | Restore the key file from your backup (it works on the next call without restarting the engine); or reset by deleting `secrets.bin` so xDownloader makes a new key on the next save, then enter the passwords again. |
| The key file was replaced with another key, or has invalid text (not 64 hex chars), or `secrets.bin` is damaged | `secrets.denied` (HTTP `503`); `secrets.bin` is left untouched | **Yes, if you have the original key file** (and `secrets.bin` is intact). **No otherwise.** | Put the original 64-character key back (works immediately without a restart); or reset by deleting `secrets.bin` and entering the passwords again. |
| The key file path is inside `XDOWNLOADER_HOME` or a sub-folder of it | `secrets.denied` (HTTP `503`); nothing is written | **Yes** — move the key file to a folder outside `XDOWNLOADER_HOME`. | Move the key file outside `XDOWNLOADER_HOME`, update `XDOWNLOADER_SECRETS_KEY_FILE`, and restart xDownloader. |
| No key file exists yet, no `secrets.bin` exists, and the key folder is not mounted | `secrets.locked` (HTTP `503`) on save; folder is not created | Nothing was saved yet. | Mount or create the key folder (outside `XDOWNLOADER_HOME`) and save the password again. |
