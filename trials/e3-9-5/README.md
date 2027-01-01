# XDWL-194 (E3.9.5) throwaway trial: NTLM and Kerberos libraries

Throwaway programs and scripts for [docs/decisions/e3-9-5.md](../../docs/decisions/e3-9-5.md).
Nothing here is part of the product Cargo workspace or lockfile; the product never uses this code.

## Layout

- `docker/` - the test domain: a Samba Active Directory domain controller (KDC, LDAP, NTLM web server on port 8080),
  an Apache with `mod_auth_gssapi` (Kerberos "Negotiate" on port 80), a client image and a build image.
- `trial/` - one small Rust program per candidate (`sspi-trial`, `gss-trial`, `cross-trial`, `ntlmclient-trial`) and a
  `baseline` without any security library, all sharing one tiny HTTP client (`src/lib.rs`). Own empty `[workspace]`, own `Cargo.lock`.
- `env.sh` - names and the throwaway passwords (they exist only inside the containers of this trial).
- `up.sh` / `down.sh` - make and remove the domain. `build.sh` - build the programs in a container. `run-matrix.sh` - run everything.

## Run

```bash
export RUSTUP_HOME=$HOME/Workspaces/.tmp/rust/rustup CARGO_HOME=$HOME/Workspaces/.tmp/rust/cargo   # any Rust toolchain
trials/e3-9-5/up.sh            # builds 3 images, starts 2 containers on a private --internal network (about 25 s)
trials/e3-9-5/build.sh         # builds the 5 programs into trials/e3-9-5/target (git-ignored), prints their sizes
trials/e3-9-5/run-matrix.sh    # every candidate, right password, wrong password, unknown principal, AES only, no ticket
trials/e3-9-5/down.sh --images # removes containers, network, volume and the four images made here
```

Needs Docker and internet for the image builds (`apt`) and the crates. Nothing is published on the host; the running domain has no way out.
