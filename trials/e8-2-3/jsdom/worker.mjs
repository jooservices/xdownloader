/**
 * Worker thread for Candidate B2 (jsdom 31.3.0).
 * Isolates each untrusted page so endless loops and memory bombs can be terminated
 * without taking down the parent harness.
 */
import { parentPort, workerData } from "node:worker_threads";
import jsdomPkg from "jsdom";
const { JSDOM } = jsdomPkg;

const { url, mode, settleMs, timeoutMs } = workerData;

function resolveHttp(raw, base) {
  if (!raw) return null;
  const trimmed = String(raw).trim();
  if (!trimmed || trimmed.startsWith("#")) return null;
  try {
    const u = new URL(trimmed, base);
    if (u.protocol !== "http:" && u.protocol !== "https:") return null;
    u.hash = "";
    return u.href;
  } catch {
    return null;
  }
}

function extractLinks(document, pageUrl) {
  const baseEl = document.querySelector("base[href]");
  const effectiveBase =
    (baseEl && resolveHttp(baseEl.getAttribute("href"), pageUrl)) || pageUrl;
  const seen = new Set();
  const out = [];

  function add(raw) {
    const u = resolveHttp(raw, effectiveBase);
    if (u && !seen.has(u)) {
      seen.add(u);
      out.push(u);
    }
  }

  function walk(root) {
    const els = root.querySelectorAll(
      "a[href], img[src], img[srcset], source[src], source[srcset], video[src], audio[src]",
    );
    for (const el of els) {
      const tag = el.tagName.toLowerCase();
      if (tag === "a") add(el.getAttribute("href"));
      else add(el.getAttribute("src"));
      if ((tag === "img" || tag === "source") && el.hasAttribute("srcset")) {
        for (const entry of el.getAttribute("srcset").split(",")) {
          const part = entry.trim().split(/\s+/)[0];
          if (part) add(part);
        }
      }
    }
    for (const el of root.querySelectorAll("*")) {
      if (el.shadowRoot) walk(el.shadowRoot);
    }
  }

  walk(document);
  return out;
}

async function fetchWithRedirectLimit(startUrl, maxRedirects = 10) {
  let current = startUrl;
  for (let hop = 0; hop <= maxRedirects; hop += 1) {
    const res = await fetch(current, {
      redirect: "manual",
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (res.status >= 300 && res.status < 400 && res.headers.has("location")) {
      current = new URL(res.headers.get("location"), current).href;
      continue;
    }
    const html = await res.text();
    return { finalUrl: current, html };
  }
  throw new Error("too_many_redirects");
}

async function main() {
  const { finalUrl, html } = await fetchWithRedirectLimit(url);

  const dom = new JSDOM(html, {
    url: finalUrl,
    runScripts: "dangerously",
    resources: "usable",
    pretendToBeVisual: true,
    beforeParse(window) {
      // jsdom does not ship window.fetch by default; expose Node's fetch only when testing
      // how a page behaves if fetch is wired in without a custom SSRF guard.
      window.fetch = (input, init) => {
        const resolved = new URL(String(input), finalUrl).href;
        return globalThis.fetch(resolved, init);
      };
      window.AbortController = globalThis.AbortController;
    },
  });

  if (mode === "security") {
    await new Promise((r) => setTimeout(r, 1500));
    const txt = dom.window.document.getElementById("result")?.textContent ?? "";
    let parsed = txt;
    try {
      parsed = JSON.parse(txt);
    } catch {
      // keep raw string
    }
    dom.window.close();
    parentPort.postMessage({ ok: true, pageResult: parsed });
    return;
  }

  await new Promise((r) => setTimeout(r, settleMs));
  const links = extractLinks(dom.window.document, finalUrl);
  dom.window.close();
  parentPort.postMessage({ ok: true, links });
}

main().catch((err) => {
  parentPort.postMessage({ ok: false, error: String(err?.message ?? err) });
});
