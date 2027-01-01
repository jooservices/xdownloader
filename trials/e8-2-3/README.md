# XDWL-362 (E8.2.3) Throwaway Trials

Throwaway benchmark and security-probe programs for [docs/decisions/e8-2-3.md](../../docs/decisions/e8-2-3.md).
Nothing under `trials/e8-2-3/` is part of the product Cargo workspace, product npm workspaces, or product lockfiles.

## Layout

- `server/` — zero-dependency local HTTP test harness (`server.mjs`, `pages.mjs`) serving:
  - 20 scripted pages (`p01`–`p17` good JS-built pages with 49 expected downloadable links; `p18` endless CPU loop, `p19` memory hog, `p20` HTTP 302 redirect loop)
  - 8 adversarial security probe pages (`sec01`–`sec08`) plus a separate `127.0.0.1` canary HTTP server recording every hit
- `cdp-rust/` — standalone Rust (`[workspace]`) CDP client (`tokio-tungstenite 0.30.0`) with an embedded `net-kit`-style HTTP proxy gate and whole-process-tree `/proc` `VmRSS` + `PSS` sampler (supports Chrome/Edge and Lightpanda)
- `rquickjs-dom/` — standalone Rust (`[workspace]`) trial embedding `rquickjs 0.15.0` (QuickJS-NG) + a minimal DOM shim + `scraper 0.29.0` link extractor
- `jsdom/` — standalone Node.js trial (`jsdom 31.3.0`) running each page in a `worker_threads` worker with `resourceLimits`
- `extension-sim/` — zero-dependency Node.js trial reproducing the existing browser extension path (`document.documentElement.outerHTML` -> `scraper 0.29.0`)
- `run-candidate.mjs` — starts the local test server, runs one candidate, and stops the server cleanly

## Quick Run

Build the two standalone Rust trials once:

```bash
(cd trials/e8-2-3/cdp-rust && cargo build --release)
(cd trials/e8-2-3/rquickjs-dom && cargo build --release)
```

Install `jsdom` if running Candidate B2:

```bash
(cd trials/e8-2-3/jsdom && npm ci --no-audit --no-fund)
```

Run any candidate:

```bash
node trials/e8-2-3/run-candidate.mjs cdp-hardened --security
node trials/e8-2-3/run-candidate.mjs cdp-raw --security
node trials/e8-2-3/run-candidate.mjs rquickjs --security
node trials/e8-2-3/run-candidate.mjs jsdom --security
node trials/e8-2-3/run-candidate.mjs extension
```

Pass `--browser /path/to/chrome` (or `CHROME_BIN`) to override the default Playwright Chromium lookup.
