# XDWL-182 (E3.9.2) throwaway trial: how to protect stored passwords on a NAS or in Docker

Throwaway program and scripts for [docs/decisions/e3-9-2.md](../../docs/decisions/e3-9-2.md).
Nothing here is part of the product Cargo workspace or lockfile; the product never uses this code.

No key, password or value is written in any file of this folder. Every key and value is made at run time from `/dev/urandom`,
travels in an environment variable of one process or a mounted file, and is never printed (the scripts print counts, modes and codes).

## Layout

- `trial/` - `vault-trial`, one small Rust program (own empty `[workspace]`, own `Cargo.lock`): one encrypted file `secrets.json`
  (XChaCha20-Poly1305, one entry per name), and three ways to get its key: `file:PATH`, `env:NAME`, `stdin` (a password, Argon2id).
  It prints the codes of the engine (`secrets.locked`, `secrets.denied`, `secrets.missing`) and never a value.
- `compose.yaml` - option B with a Docker (Compose) file secret.
- `env.sh` - names and the run-time generators of keys and values. `up.sh` / `down.sh` - build and clean. `run-matrix.sh` - every measurement.

## Run

```bash
export RUSTUP_HOME=$HOME/Workspaces/.tmp/rust/rustup CARGO_HOME=$HOME/Workspaces/.tmp/rust/cargo   # any Rust toolchain
trials/e3-9-2/up.sh                          # builds the program, gets the image ubuntu:24.04 (about 10 s with a warm cache)
trials/e3-9-2/run-matrix.sh                  # every section, about 1 minute
trials/e3-9-2/run-matrix.sh one a-readers    # ONE measurement (names in the header of run-matrix.sh)
trials/e3-9-2/down.sh --images               # removes containers, volumes, the work folder and the image when up.sh pulled it
```

Needs Docker with Compose and a Rust toolchain. Nothing is published on the host. Containers and volumes are named `xdl-e3-9-2-*`.
