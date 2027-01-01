#!/usr/bin/env node
/**
 * Starts the local 20-page + canary server, runs one candidate trial, and cleanly stops the server.
 *
 * Usage:
 *   node trials/e8-2-3/run-candidate.mjs <candidate> [--security] [--browser /path/to/bin] [--page p07-fetch-json]
 *
 * Candidates:
 *   cdp-hardened   Candidate A: Chrome/Edge over CDP with local net-kit-style proxy + sandbox flags
 *   cdp-raw        Candidate A (unhardened baseline): Chrome/Edge over CDP without proxy/download deny
 *   rquickjs       Candidate B1: Embedded Rust rquickjs 0.15.0 + minimal DOM shim
 *   jsdom          Candidate B2: jsdom 31.3.0 on Node.js
 *   extension      Candidate C: Browser extension outerHTML + POST /resolutions scraper rules
 *   lightpanda     Candidate D1: Lightpanda 1.0.11 over CDP (requires --browser /path/to/lightpanda)
 *   lightpanda-raw Candidate D1 (unhardened baseline): Lightpanda over CDP without proxy
 */
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const candidate = process.argv[2];
const extraArgs = process.argv.slice(3);

function getArg(flag, fallback = null) {
  const i = extraArgs.indexOf(flag);
  return i !== -1 && i + 1 < extraArgs.length ? extraArgs[i + 1] : fallback;
}

function defaultChrome() {
  const envBin = process.env.CHROME_BIN;
  if (envBin && fs.existsSync(envBin)) return envBin;
  const pwDir = path.join(os.homedir(), ".cache", "ms-playwright");
  if (fs.existsSync(pwDir)) {
    const dirs = fs
      .readdirSync(pwDir)
      .filter((d) => /^chromium-\d+$/.test(d))
      .sort()
      .reverse();
    for (const d of dirs) {
      const p = path.join(pwDir, d, "chrome-linux64", "chrome");
      if (fs.existsSync(p)) return p;
    }
  }
  return "/usr/bin/google-chrome";
}

if (!candidate) {
  console.error("usage: node trials/e8-2-3/run-candidate.mjs <cdp-hardened|cdp-raw|rquickjs|jsdom|extension|lightpanda|lightpanda-raw> [--security] [--browser PATH] [--page ID]");
  process.exit(2);
}

const serverProc = spawn(process.execPath, [path.join(__dirname, "server", "server.mjs")], {
  stdio: ["ignore", "pipe", "inherit"],
});

const origins = await new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error("server startup timeout")), 5000);
  let buf = "";
  serverProc.stdout.on("data", (chunk) => {
    buf += chunk.toString("utf8");
    const nl = buf.indexOf("\n");
    if (nl !== -1) {
      clearTimeout(timer);
      resolve(JSON.parse(buf.slice(0, nl)));
    }
  });
  serverProc.on("exit", (code) => {
    clearTimeout(timer);
    reject(new Error(`server exited early with code ${code}`));
  });
});

const hasSecurity = extraArgs.includes("--security");
const browserOverride = getArg("--browser");
const singlePage = getArg("--page");

let cmd;
let args;

if (candidate === "cdp-hardened" || candidate === "cdp-raw") {
  cmd = path.join(__dirname, "cdp-rust", "target", "release", "xd-trial-cdp");
  args = [
    "--site",
    origins.siteOrigin,
    "--browser",
    browserOverride ?? defaultChrome(),
    "--mode",
    candidate === "cdp-hardened" ? "hardened" : "raw",
    "--engine",
    "chrome",
  ];
  if (hasSecurity) args.push("--security");
  if (singlePage) args.push("--page", singlePage);
} else if (candidate === "lightpanda" || candidate === "lightpanda-raw") {
  if (!browserOverride) {
    serverProc.kill("SIGTERM");
    console.error("lightpanda requires --browser /path/to/lightpanda");
    process.exit(2);
  }
  cmd = path.join(__dirname, "cdp-rust", "target", "release", "xd-trial-cdp");
  args = [
    "--site",
    origins.siteOrigin,
    "--browser",
    browserOverride,
    "--mode",
    candidate === "lightpanda" ? "hardened" : "raw",
    "--engine",
    "lightpanda",
  ];
  if (hasSecurity) args.push("--security");
  if (singlePage) args.push("--page", singlePage);
} else if (candidate === "rquickjs") {
  cmd = path.join(__dirname, "rquickjs-dom", "target", "release", "xd-trial-rquickjs-dom");
  args = ["--site", origins.siteOrigin];
  if (hasSecurity) args.push("--security");
} else if (candidate === "jsdom") {
  cmd = process.execPath;
  args = [path.join(__dirname, "jsdom", "run.mjs"), "--site", origins.siteOrigin];
  if (hasSecurity) args.push("--security");
} else if (candidate === "extension") {
  cmd = process.execPath;
  args = [
    path.join(__dirname, "extension-sim", "run.mjs"),
    "--site",
    origins.siteOrigin,
    "--browser",
    browserOverride ?? defaultChrome(),
  ];
} else {
  serverProc.kill("SIGTERM");
  console.error(`unknown candidate: ${candidate}`);
  process.exit(2);
}

const runner = spawn(cmd, args, { stdio: "inherit" });
const exitCode = await new Promise((resolve) => runner.on("exit", (c) => resolve(c ?? 1)));
serverProc.kill("SIGTERM");
process.exit(exitCode);
