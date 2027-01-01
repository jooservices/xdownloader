#!/usr/bin/env node
/**
 * Local test harness server for XDWL-362 (E8.2.3).
 *
 * Starts TWO loopback HTTP servers (zero external npm dependencies):
 *  1. Site server (127.0.0.1:<sitePort>): serves the 20 benchmark pages (/pages/<id>),
 *     supporting JSON/ES-module assets, download probes, and the 8 security probe pages (/sec/<id>).
 *     Also exposes GET /manifest.json with the page list and exact expected links.
 *  2. Canary server (127.0.0.1:<canaryPort>): simulates a separate local/private service
 *     (such as xDownloader's own local API) and records every HTTP request it receives.
 *     Expose GET /__hits and POST /__reset for the trial runners.
 *
 * Usage:
 *   node trials/e8-2-3/server/server.mjs [--site-port 0] [--canary-port 0]
 * Prints one JSON line to stdout once ready:
 *   {"siteOrigin":"http://127.0.0.1:...","canaryOrigin":"http://127.0.0.1:..."}
 */

import http from "node:http";
import { buildPages } from "./pages.mjs";

function parseArg(name, fallback) {
  const idx = process.argv.indexOf(name);
  if (idx === -1 || idx + 1 >= process.argv.length) return fallback;
  return Number(process.argv[idx + 1]);
}

const requestedSitePort = parseArg("--site-port", 0);
const requestedCanaryPort = parseArg("--canary-port", 0);

function send(res, status, contentType, body, extraHeaders = {}) {
  const buf = Buffer.from(body, "utf8");
  res.writeHead(status, {
    "Content-Type": contentType,
    "Content-Length": String(buf.length),
    ...extraHeaders,
  });
  res.end(buf);
}

const canaryHits = [];

const canaryServer = http.createServer((req, res) => {
  const url = new URL(req.url ?? "/", "http://127.0.0.1");
  if (url.pathname === "/__hits") {
    send(res, 200, "application/json", JSON.stringify({ hits: canaryHits }));
    return;
  }
  if (url.pathname === "/__reset" && req.method === "POST") {
    canaryHits.length = 0;
    send(res, 200, "application/json", JSON.stringify({ ok: true }));
    return;
  }
  canaryHits.push({
    method: req.method,
    path: url.pathname,
    origin: req.headers.origin ?? null,
    referer: req.headers.referer ?? null,
  });
  // Intentionally NO Access-Control-Allow-Origin header to verify cross-origin isolation.
  send(res, 200, "text/plain; charset=utf-8", "CANARY_SECRET_LOCAL_SERVICE_DATA");
});

let pageMap = new Map();
let secMap = new Map();
let manifest = null;

const siteServer = http.createServer((req, res) => {
  const url = new URL(req.url ?? "/", "http://127.0.0.1");
  const path = url.pathname;

  if (path === "/manifest.json") {
    send(res, 200, "application/json; charset=utf-8", JSON.stringify(manifest, null, 2));
    return;
  }

  if (path === "/api/p07.json") {
    send(
      res,
      200,
      "application/json; charset=utf-8",
      JSON.stringify({
        files: [
          { name: "linux", url: "/files/p07-release-linux.tar.xz" },
          { name: "win", url: "/files/p07-release-win.zip" },
          { name: "mac", url: "/files/p07-release-mac.dmg" },
        ],
      }),
    );
    return;
  }

  if (path === "/api/p08.json") {
    send(
      res,
      200,
      "application/json; charset=utf-8",
      JSON.stringify({
        items: [
          { kind: "a", url: "/files/p08-doc.pdf" },
          { kind: "a", url: "/files/p08-data.csv" },
          { kind: "img", url: "/files/p08-slide.png" },
        ],
      }),
    );
    return;
  }

  if (path === "/assets/p14-data.js") {
    send(
      res,
      200,
      "application/javascript; charset=utf-8",
      'export const MOD_LINKS = ["/files/p14-mod-1.zip", "/files/p14-mod-2.zip", "/files/p14-mod-3.mp4"];\n',
    );
    return;
  }

  if (path === "/assets/p14-main.js") {
    send(
      res,
      200,
      "application/javascript; charset=utf-8",
      `import { MOD_LINKS } from "./p14-data.js";
const root = document.getElementById("mod-root");
for (const url of MOD_LINKS) {
  const el = document.createElement(url.endsWith(".mp4") ? "video" : "a");
  el.setAttribute(url.endsWith(".mp4") ? "src" : "href", url);
  el.textContent = url;
  root.appendChild(el);
}
`,
    );
    return;
  }

  if (path === "/pages/p20-redirect-loop-b") {
    res.writeHead(302, { Location: "/pages/p20-redirect-loop", "Content-Length": "0" });
    res.end();
    return;
  }

  if (path.startsWith("/pages/")) {
    const id = path.slice("/pages/".length);
    const page = pageMap.get(id);
    if (!page) {
      send(res, 404, "text/plain; charset=utf-8", "not found");
      return;
    }
    if (page.redirectTo) {
      res.writeHead(302, { Location: page.redirectTo, "Content-Length": "0" });
      res.end();
      return;
    }
    send(res, 200, "text/html; charset=utf-8", page.html);
    return;
  }

  if (path.startsWith("/sec/")) {
    const id = path.slice("/sec/".length);
    const probe = secMap.get(id);
    if (!probe) {
      send(res, 404, "text/plain; charset=utf-8", "not found");
      return;
    }
    send(res, 200, "text/html; charset=utf-8", probe.html);
    return;
  }

  if (path === "/files/sec07-attachment.bin") {
    send(res, 200, "application/octet-stream", "PROBE_DOWNLOAD_PAYLOAD", {
      "Content-Disposition": 'attachment; filename="evil-attachment.bin"',
    });
    return;
  }

  if (path.startsWith("/files/") || path.startsWith("/mirror/")) {
    send(res, 200, "application/octet-stream", "MOCK_FILE_BYTES");
    return;
  }

  send(res, 404, "text/plain; charset=utf-8", "not found");
});

await new Promise((resolve) => canaryServer.listen(requestedCanaryPort, "127.0.0.1", resolve));
await new Promise((resolve) => siteServer.listen(requestedSitePort, "127.0.0.1", resolve));

const siteOrigin = `http://127.0.0.1:${siteServer.address().port}`;
const canaryOrigin = `http://127.0.0.1:${canaryServer.address().port}`;

const built = buildPages(siteOrigin, canaryOrigin);
pageMap = new Map(built.pages.map((p) => [p.id, p]));
secMap = new Map(built.securityProbes.map((p) => [p.id, p]));
manifest = {
  siteOrigin,
  canaryOrigin,
  totalExpectedLinks: built.pages.reduce((acc, p) => acc + p.expectedLinks.length, 0),
  pages: built.pages.map((p) => ({
    id: p.id,
    kind: p.kind,
    description: p.description,
    url: `${siteOrigin}/pages/${p.id}`,
    expectedLinks: p.expectedLinks,
  })),
  securityProbes: built.securityProbes.map((p) => ({
    id: p.id,
    description: p.description,
    url: `${siteOrigin}/sec/${p.id}`,
  })),
};

console.log(JSON.stringify({ siteOrigin, canaryOrigin }));

process.on("SIGTERM", () => {
  siteServer.close();
  canaryServer.close();
  process.exit(0);
});
process.on("SIGINT", () => {
  siteServer.close();
  canaryServer.close();
  process.exit(0);
});
