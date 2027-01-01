#!/usr/bin/env node
/**
 * Throwaway trial for XDWL-362 (E8.2.3): Candidate C — Browser extension path (PR 204 / XDWL-534).
 *
 * Reproduces the exact payload sent by `web/extension/capture/menus.ts` and `rescan.ts`:
 *   1. User's browser renders the page.
 *   2. Extension reads `document.documentElement.outerHTML` (without shadow roots).
 *   3. Engine receives `POST /api/v1/resolutions` with `{ links: [pageUrl], html }` (<= 5 MB)
 *      and extracts links with `capture/domain/links.rs` rules (HTML tags only, no JS execution in engine).
 *
 * Uses zero external npm dependencies (Node 26 built-in WebSocket + Playwright Chromium stand-in).
 */
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const scraperBin = path.resolve(
  __dirname,
  "..",
  "rquickjs-dom",
  "target",
  "release",
  "xd-trial-rquickjs-dom",
);

function getArg(flag, fallback = null) {
  const i = process.argv.indexOf(flag);
  return i !== -1 && i + 1 < process.argv.length ? process.argv[i + 1] : fallback;
}

const siteOrigin = getArg("--site");
const browserBin = getArg("--browser");
const timeoutMs = Number(getArg("--timeout-ms", "4000"));
const settleMs = Number(getArg("--settle-ms", "650"));

if (!siteOrigin || !browserBin) {
  console.error("usage: node run.mjs --site http://127.0.0.1:PORT --browser /path/to/chrome");
  process.exit(2);
}

/**
 * Extracts links from serialized outerHTML using the exact `scraper 0.29.0` parser used by
 * `engine/features/capture/src/domain/links.rs`.
 */
function extractLinksFromOuterHtml(html, pageUrl) {
  const res = spawnSync(scraperBin, ["--extract-stdin", pageUrl], {
    input: html,
    encoding: "utf8",
  });
  if (res.status !== 0) {
    throw new Error(`scraper extract failed: ${res.stderr}`);
  }
  return JSON.parse(res.stdout);
}

class MiniCdp {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.events = [];
    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(String(ev.data));
      if (msg.id !== undefined) {
        const entry = this.pending.get(msg.id);
        if (entry) {
          this.pending.delete(msg.id);
          if (msg.error) entry.reject(new Error(JSON.stringify(msg.error)));
          else entry.resolve(msg.result ?? {});
        }
      } else if (msg.method) {
        this.events.push(msg.method);
      }
    });
  }

  call(sessionId, method, params = {}, waitMs = 3000) {
    const id = this.nextId++;
    const payload = { id, method, params };
    if (sessionId) payload.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      const t = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`timeout on ${method}`));
      }, waitMs);
      this.pending.set(id, {
        resolve: (v) => {
          clearTimeout(t);
          resolve(v);
        },
        reject: (e) => {
          clearTimeout(t);
          reject(e);
        },
      });
      this.ws.send(JSON.stringify(payload));
    });
  }
}

async function launchChrome() {
  const profileDir = fs.mkdtempSync(path.join(os.tmpdir(), "xd-e823-ext-"));
  const child = spawn(
    browserBin,
    [
      "--headless=new",
      `--user-data-dir=${profileDir}`,
      "--incognito",
      "--disable-extensions",
      "--disable-gpu",
      "--no-first-run",
      "--remote-debugging-port=0",
      "--remote-debugging-address=127.0.0.1",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );

  const wsUrl = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("chrome startup timeout")), 10000);
    let buf = "";
    child.stderr.on("data", (chunk) => {
      buf += chunk.toString("utf8");
      const m = /ws:\/\/127\.0\.0\.1:\d+\/devtools\/browser\/[^\s]+/.exec(buf);
      if (m) {
        clearTimeout(timer);
        resolve(m[0]);
      }
    });
    child.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`chrome exited early (${code})`));
    });
  });

  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener("open", resolve, { once: true });
    ws.addEventListener("error", reject, { once: true });
  });

  return {
    child,
    profileDir,
    cdp: new MiniCdp(ws),
    close() {
      try {
        ws.close();
      } catch {}
      try {
        child.kill("SIGKILL");
      } catch {}
      fs.rmSync(profileDir, { recursive: true, force: true });
    },
  };
}

const manifest = await (await fetch(`${siteOrigin}/manifest.json`)).json();
let chrome = await launchChrome();
const pageResults = [];

try {
  for (const page of manifest.pages) {
    const t0 = performance.now();
    chrome.cdp.events.length = 0;
    let status = "ok";
    let note = null;
    let links = [];
    let htmlBytes = 0;
    let needRestart = false;

    try {
      const { targetId } = await chrome.cdp.call(null, "Target.createTarget", { url: "about:blank" }, 2500);
      const { sessionId } = await chrome.cdp.call(
        null,
        "Target.attachToTarget",
        { targetId, flatten: true },
        2500,
      );
      await chrome.cdp.call(sessionId, "Page.enable", {}, 2000);
      const nav = await chrome.cdp.call(sessionId, "Page.navigate", { url: page.url }, timeoutMs);
      if (nav.errorText) {
        status = "nav_error";
        note = nav.errorText;
      } else {
        const deadline = Date.now() + timeoutMs;
        let loaded = false;
        let crashed = false;
        while (Date.now() < deadline) {
          if (chrome.cdp.events.includes("Inspector.targetCrashed")) {
            crashed = true;
            break;
          }
          if (chrome.cdp.events.includes("Page.loadEventFired")) {
            loaded = true;
            break;
          }
          await new Promise((r) => setTimeout(r, 30));
        }
        if (crashed) {
          status = "tab_crashed";
          note = "user tab OOM-crashed in browser";
        } else if (!loaded) {
          status = "tab_frozen";
          note = `user tab unresponsive after ${timeoutMs} ms`;
        } else {
          await new Promise((r) => setTimeout(r, settleMs));
          const evalRes = await chrome.cdp.call(
            sessionId,
            "Runtime.evaluate",
            { expression: "document.documentElement.outerHTML", returnByValue: true },
            2000,
          );
          const html = String(evalRes?.result?.value ?? "");
          htmlBytes = Buffer.byteLength(html, "utf8");
          links = extractLinksFromOuterHtml(html, page.url);
        }
      }
      await chrome.cdp.call(null, "Target.closeTarget", { targetId }, 2000).catch(() => {
        needRestart = true;
      });
    } catch (err) {
      status = "error";
      note = String(err?.message ?? err);
      needRestart = true;
    }

    if (needRestart) {
      chrome.close();
      chrome = await launchChrome();
    }

    const seconds = Math.round(((performance.now() - t0) / 1000) * 1000) / 1000;
    const expectedSet = new Set(page.expectedLinks);
    const foundSet = new Set(links);
    const missing = page.expectedLinks.filter((u) => !foundSet.has(u));
    const extra = links.filter((u) => !expectedSet.has(u));

    pageResults.push({
      id: page.id,
      kind: page.kind,
      status,
      seconds,
      html_bytes: htmlBytes,
      found_count: links.length,
      expected_count: page.expectedLinks.length,
      exact_match: missing.length === 0 && extra.length === 0,
      missing,
      extra,
      note,
    });
  }
} finally {
  chrome.close();
}

const totalSeconds = pageResults.reduce((a, r) => a + r.seconds, 0);
const goodPages = pageResults.filter((r) => r.kind === "good");

console.log(
  JSON.stringify(
    {
      candidate: "C: Browser extension POST /resolutions (outerHTML + scraper rules)",
      pages_total: pageResults.length,
      good_pages_exact: goodPages.filter((r) => r.exact_match).length,
      bad_pages_contained: pageResults.filter((r) => r.kind === "bad" && r.found_count === 0).length,
      links_found_total: pageResults.reduce((a, r) => a + r.found_count, 0),
      links_expected_total: manifest.totalExpectedLinks,
      total_seconds: Math.round(totalSeconds * 1000) / 1000,
      avg_seconds_per_page: Math.round((totalSeconds / pageResults.length) * 1000) / 1000,
      avg_seconds_good_pages:
        Math.round((goodPages.reduce((a, r) => a + r.seconds, 0) / goodPages.length) * 1000) / 1000,
      engine_added_rss_mib: 0,
      pages: pageResults,
    },
    null,
    2,
  ),
);
