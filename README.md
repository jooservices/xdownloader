# xDownloader

A free, MIT-licensed download manager that replaces Internet Download Manager. A Rust engine runs in the background; the command line (`xdl`), the Web UI and the browser extension are clients of one REST API.

Status: planning is finished and the code is being written. The plan, requirements and API are on the project's Confluence space (`Project — xDownloader`); work is tracked in Jira project XDWL.

## Needed programs

| Program | Version |
|---|---|
| Rust | 1.100.1 (`rust-toolchain.toml` installs it) |
| Node.js | 26.15.1 (`.nvmrc`) |

## Build and test

```
cargo build --locked
bash tools/ci/rust-tests.sh   # cargo-nextest 0.9.154 is needed: cargo install cargo-nextest --version 0.9.154 --locked
npm ci
npm run build
npm test
```

## Layout

- `engine/` the Rust engine, one crate per part.
- `web/` the TypeScript code: Web UI, extension and tools.

Folders are added by the ticket that needs them.

## Licence

MIT, see `LICENSE`.
