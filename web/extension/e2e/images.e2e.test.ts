import { createServer } from "node:http";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium, expect, request, test, type APIRequestContext } from "@playwright/test";
import { PAGE_QUERY, runMenu, type MenuTools } from "../capture/menus.ts";
import { readyWorker } from "./worker.ts";

const EXTENSION = resolve("dist/chrome-mv3");

const LARGE_SVG = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="480" height="320"></svg>');
const SMALL_SVG = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"></svg>');

const GALLERY_HTML = `<!doctype html>
<html>
  <head><title>Gallery</title></head>
  <body>
    <img id="small" width="32" height="32" src="/icon.svg" alt="Icon">
    <img id="ac1" width="480" height="320" sizes="480px" alt="Alpine"
         src="/ac1/480.svg"
         srcset="/ac1/480.svg 480w, /ac1/1080.svg 1080w, /ac1/2160.svg 2160w">
    <img id="ac1-dup" width="480" height="320" sizes="480px" alt="Alpine again"
         src="/ac1/480.svg"
         srcset="/ac1/480.svg 480w, /ac1/2160.svg 2160w">
    <img id="ac2" width="480" height="320" sizes="480px" alt="Fallback"
         src="/ac2/480.svg"
         srcset="/ac2/480.svg 480w, /ac2/1080.svg 1080w, /ac2/2160.svg 2160w">
  </body>
</html>`;

async function probeLinks(api: APIRequestContext, links: string[]): Promise<Array<{ link: string; alive: boolean; size: number | null; code: string | null }>> {
  const answers = [];
  for (const link of links) {
    const reply = await api.head(link);
    const ok = reply.status() >= 200 && reply.status() < 300;
    answers.push({
      link,
      alive: ok,
      size: ok ? LARGE_SVG.length : null,
      code: ok ? null : "source.missing",
    });
  }
  return answers;
}

test("XDWL-292 AC1 & AC2 integration: extension collects 2160w, falls back on 404 with image.fallback, and posts via /resolutions", async () => {
  const profilePath = await mkdtemp(join(tmpdir(), "xdownloader-images-"));
  const server = createServer((req, res) => {
    if (req.url === "/gallery") {
      res.writeHead(200, { "Content-Type": "text/html" });
      res.end(GALLERY_HTML);
      return;
    }
    if (req.url === "/ac2/2160.svg") {
      res.writeHead(404);
      res.end();
      return;
    }
    const body = req.url === "/icon.svg" ? SMALL_SVG : LARGE_SVG;
    res.writeHead(200, { "Content-Type": "image/svg+xml", "Content-Length": String(body.length) });
    res.end(req.method === "HEAD" ? undefined : body);
  });
  await new Promise<void>((ok) => server.listen(0, "127.0.0.1", ok));
  const address = server.address();
  if (address === null || typeof address === "string") throw new Error("server failed");
  const origin = `http://127.0.0.1:${String(address.port)}`;
  const api = await request.newContext();
  const context = await chromium.launchPersistentContext(profilePath, {
    channel: "chromium",
    headless: true,
    args: [`--disable-extensions-except=${EXTENSION}`, `--load-extension=${EXTENSION}`],
  });
  try {
    const worker = await readyWorker(context);
    const page = await context.newPage();
    const galleryUrl = `${origin}/gallery`;
    await page.goto(galleryUrl, { waitUntil: "networkidle" });

    // Ask the real content script (caught.js) injected into the active tab, retrying until document_idle runs.
    let pageAnswer: unknown;
    await expect
      .poll(async () => {
        pageAnswer = await worker.evaluate(
          async (query) => {
            const tabs = await chrome.tabs.query({ active: true, currentWindow: true });
            const tabId = tabs[0]?.id;
            if (tabId === undefined) return undefined;
            return chrome.tabs.sendMessage(tabId, query).catch(() => undefined);
          },
          { type: PAGE_QUERY, what: "images" },
        );
        return pageAnswer !== undefined;
      })
      .toBe(true);

    const posted: Array<{ method: string; path: string; body: unknown }> = [];
    const opened: string[] = [];
    const logs: string[] = [];
    const tools: MenuTools = {
      has: async () => true,
      request: async () => true,
      create: () => undefined,
      tabs: async () => [],
      askPage: async () => pageAnswer,
      tell: async () => undefined,
      call: async <T>(method: string, path: string, body?: unknown): Promise<T> => {
        posted.push({ method, path, body });
        if (path === "/link-checks") {
          const { links } = body as { links: string[] };
          return (await probeLinks(api, links)) as T;
        }
        return { id: "res_gallery" } as T;
      },
      headers: async () => [],
      open: (url) => opened.push(url),
      engineOrigin: () => "http://127.0.0.1:17480",
      log: (code) => logs.push(code),
    };

    await runMenu("images", { pageUrl: galleryUrl }, { id: 1, url: galleryUrl, incognito: false }, tools);

    // AC1: 2160w is kept; icon (<100px) and duplicate are excluded.
    // AC2: /ac2/2160.svg answered 404, so visible /ac2/480.svg is used and image.fallback is logged.
    expect(logs).toEqual(["image.fallback"]);
    expect(opened).toEqual(["http://127.0.0.1:17480/downloads/add/files?id=res_gallery"]);
    const resolutionCall = posted.find((entry) => entry.path === "/resolutions");
    expect(resolutionCall).toEqual({
      method: "POST",
      path: "/resolutions",
      body: {
        links: [galleryUrl],
        html: `<!doctype html><html><head><title>Gallery</title></head><body><img src="${origin}/ac1/2160.svg" alt="Alpine"><img src="${origin}/ac2/480.svg" alt="Fallback"></body></html>`,
      },
    });
  } finally {
    await context.close();
    await api.dispose();
    await new Promise<void>((ok) => server.close(() => ok()));
    await rm(profilePath, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
});
