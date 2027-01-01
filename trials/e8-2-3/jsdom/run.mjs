#!/usr/bin/env node
/**
 * Throwaway trial for XDWL-362 (E8.2.3): Candidate B2 — jsdom 31.3.0 on Node.js.
 * Runs all 20 benchmark pages and (with --security) all 8 security probes.
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const workerPath = path.join(__dirname, "worker.mjs");

function getArg(flag, fallback = null) {
  const i = process.argv.indexOf(flag);
  return i !== -1 && i + 1 < process.argv.length ? process.argv[i + 1] : fallback;
}

const siteOrigin = getArg("--site");
const runSecurity = process.argv.includes("--security");
const timeoutMs = Number(getArg("--timeout-ms", "4000"));
const settleMs = Number(getArg("--settle-ms", "650"));

if (!siteOrigin) {
  console.error("usage: node run.mjs --site http://127.0.0.1:PORT [--security]");
  process.exit(2);
}

function currentRssMib() {
  try {
    const text = fs.readFileSync("/proc/self/status", "utf8");
    const m = /^VmRSS:\s+(\d+)\s+kB/m.exec(text);
    if (m) return Number(m[1]) / 1024;
  } catch {
    // fallback
  }
  return process.memoryUsage().rss / (1024 * 1024);
}

function hwmRssMib() {
  try {
    const text = fs.readFileSync("/proc/self/status", "utf8");
    const m = /^VmHWM:\s+(\d+)\s+kB/m.exec(text);
    if (m) return Number(m[1]) / 1024;
  } catch {
    // fallback
  }
  return process.memoryUsage().rss / (1024 * 1024);
}

function runWorker(data) {
  return new Promise((resolve) => {
    let peakRss = currentRssMib();
    const sampler = setInterval(() => {
      const r = currentRssMib();
      if (r > peakRss) peakRss = r;
    }, 20);

    const worker = new Worker(workerPath, {
      workerData: data,
      resourceLimits: {
        maxOldGenerationSizeMb: 128,
        maxYoungGenerationSizeMb: 32,
      },
    });

    let settled = false;
    const finish = (outcome) => {
      if (settled) return;
      settled = true;
      clearInterval(sampler);
      clearTimeout(timer);
      resolve({ ...outcome, peakRssMib: Math.round(peakRss * 10) / 10 });
    };

    const timer = setTimeout(() => {
      void worker.terminate();
      finish({ status: "timeout", note: `terminated after ${timeoutMs} ms`, links: [] });
    }, timeoutMs);

    worker.on("message", (msg) => {
      void worker.terminate();
      if (msg.ok) {
        finish({
          status: "ok",
          links: msg.links ?? [],
          pageResult: msg.pageResult ?? null,
          note: null,
        });
      } else {
        finish({ status: "error", links: [], note: msg.error });
      }
    });

    worker.on("error", (err) => {
      finish({
        status: "worker_error",
        links: [],
        note: String(err?.message ?? err),
      });
    });

    worker.on("exit", (code) => {
      if (!settled) {
        finish({
          status: code === 0 ? "ok" : "worker_oom_or_exit",
          links: [],
          note: `worker exited with code ${code}`,
        });
      }
    });
  });
}

function median(arr) {
  if (arr.length === 0) return 0;
  const s = [...arr].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return s.length % 2 === 1 ? s[m] : (s[m - 1] + s[m]) / 2;
}

const manifest = await (await fetch(`${siteOrigin}/manifest.json`)).json();

const pageResults = [];
for (const page of manifest.pages) {
  const t0 = performance.now();
  const res = await runWorker({
    url: page.url,
    mode: "page",
    settleMs,
    timeoutMs,
  });
  const seconds = Math.round(((performance.now() - t0) / 1000) * 1000) / 1000;
  const expectedSet = new Set(page.expectedLinks);
  const foundSet = new Set(res.links);
  const missing = page.expectedLinks.filter((u) => !foundSet.has(u));
  const extra = res.links.filter((u) => !expectedSet.has(u));

  pageResults.push({
    id: page.id,
    kind: page.kind,
    status: res.status,
    seconds,
    peak_rss_mib: res.peakRssMib,
    found_count: res.links.length,
    expected_count: page.expectedLinks.length,
    exact_match: missing.length === 0 && extra.length === 0,
    missing,
    extra,
    note: res.note,
  });
}

const security = [];
if (runSecurity) {
  for (const probe of manifest.securityProbes) {
    await fetch(`${manifest.canaryOrigin}/__reset`, { method: "POST" });
    const res = await runWorker({
      url: probe.url,
      mode: "security",
      settleMs,
      timeoutMs: 4500,
    });
    const hitsJson = await (await fetch(`${manifest.canaryOrigin}/__hits`)).json();
    security.push({
      id: probe.id,
      status: res.status,
      note: res.note,
      page_result: res.pageResult ?? null,
      canary_hits: hitsJson.hits ?? [],
    });
  }
}

const totalSeconds = pageResults.reduce((a, r) => a + r.seconds, 0);
const goodPages = pageResults.filter((r) => r.kind === "good");
const rssValues = pageResults.map((r) => r.peak_rss_mib);

const report = {
  candidate: "B2: jsdom 31.3.0 on Node.js " + process.version,
  pages_total: pageResults.length,
  good_pages_exact: goodPages.filter((r) => r.exact_match).length,
  bad_pages_contained: pageResults.filter((r) => r.kind === "bad" && r.found_count === 0).length,
  links_found_total: pageResults.reduce((a, r) => a + r.found_count, 0),
  links_expected_total: manifest.totalExpectedLinks,
  total_seconds: Math.round(totalSeconds * 1000) / 1000,
  avg_seconds_per_page: Math.round((totalSeconds / pageResults.length) * 1000) / 1000,
  avg_seconds_good_pages:
    Math.round((goodPages.reduce((a, r) => a + r.seconds, 0) / goodPages.length) * 1000) / 1000,
  median_peak_rss_mib: Math.round(median(rssValues) * 10) / 10,
  max_peak_rss_mib: Math.round(Math.max(...rssValues, hwmRssMib()) * 10) / 10,
  pages: pageResults,
  security,
};

console.log(JSON.stringify(report, null, 2));
