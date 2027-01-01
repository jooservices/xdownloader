# XDWL-276 (E5.3.5) throwaway trial: signing of rule files

Throwaway scripts for [docs/decisions/e5-3-5.md](../../docs/decisions/e5-3-5.md). Nothing here is part of the product Cargo
workspace or lockfile; the product never uses this code. **No real key is here or is ever made here**: every key is generated in a
temporary folder (`mktemp -d`) and removed when the script ends.

- `sample/rules.json` - a made-up rule file (273 bytes) that is signed and verified.
- `run.sh` - signs and verifies it with openssl (ed25519), `ssh-keygen -Y` (ed25519) and minisign 2.0.1 (fetched from its GitHub
  release into the temp folder, checked with the author's published public key); prints sizes and times; checks that a changed file is refused.
- `verify/` + `verify.sh` - a 30-line Rust program (own empty `[workspace]`, own `Cargo.lock`) that verifies the minisign signatures with the crate `minisign-verify` 0.3.2.

```bash
trials/e5-3-5/run.sh         # about 25 s (most of it is the 1.7 s minisign SLH-DSA signing, 5 times, and the download)
export RUSTUP_HOME=$HOME/Workspaces/.tmp/rust/rustup CARGO_HOME=$HOME/Workspaces/.tmp/rust/cargo PATH=$RUSTUP_HOME/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH
trials/e5-3-5/verify.sh      # builds and runs the Rust verifier (a few seconds)
```

Needs: `openssl` 3, `ssh-keygen` (OpenSSH 8.1 or newer), `curl`, `tar`, Linux x86_64 (the minisign release file is `-linux`).
