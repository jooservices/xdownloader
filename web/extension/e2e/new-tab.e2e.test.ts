import { createServer } from "node:http";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test, chromium, type BrowserContext, type Download, type Page, type Worker } from "@playwright/test";

const extensionPath = resolve("dist/chrome-mv3");
const BLOCK_POPUPS = 2;
const t0 = Date.now();
const trace = (message: string): void => {
  console.log(`TRACE +${String(Date.now() - t0)}ms ${message}`);
};

interface Rig {
  context: BrowserContext;
  extensionHost: string;
  port: number;
  zipRequests: () => number;
  downloads: Download[];
}

interface Options {
  channel: "chromium" | "msedge";
  blockPopups: boolean;
}

async function launch(profilePath: string, options: Options): Promise<BrowserContext | null> {
  if (options.blockPopups) {
    await mkdir(join(profilePath, "Default"), { recursive: true });
    const preferences = { profile: { default_content_setting_values: { popups: BLOCK_POPUPS } } };
    await writeFile(join(profilePath, "Default", "Preferences"), JSON.stringify(preferences));
  }
  try {
    return await chromium.launchPersistentContext(profilePath, {
      channel: options.channel,
      headless: true,
      args: [`--disable-extensions-except=${extensionPath}`, `--load-extension=${extensionPath}`],
    });
  } catch (error) {
    if (options.channel === "msedge" && String(error).includes("is not found")) return null;
    throw error;
  }
}

// Playwright reports a service worker as soon as it exists, before its script has run. A download that starts before the script has
// added its listener is never seen by the extension, so the click waits for the listener the capture depends on.
async function listening(worker: Worker): Promise<void> {
  await worker.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const check = (): void => {
          if (chrome.downloads.onCreated.hasListeners()) resolve();
          else setTimeout(check, 10);
        };
        check();
      }),
  );
}

async function withRig(options: Options, run: (rig: Rig) => Promise<void>): Promise<void> {
  const profilePath = await mkdtemp(join(tmpdir(), "xdownloader-new-tab-"));
  let zipRequests = 0;
  const server = createServer((request, response) => {
    if (request.url === "/") {
      response.writeHead(200, { "Content-Type": "text/html" });
      response.end('<a href="/sample.zip" target="_blank">ZIP</a>');
      return;
    }
    if (request.url !== "/sample.zip") {
      response.writeHead(404);
      response.end();
      return;
    }
    zipRequests += 1;
    trace(`zip request ${String(zipRequests)}`);
    response.writeHead(200, {
      "Content-Type": "application/zip",
      "Content-Disposition": "attachment; filename=sample.zip",
    });
    response.end("PK\u0003\u0004");
  });
  await new Promise<void>((resolveListen, rejectListen) => {
    server.once("error", rejectListen);
    server.listen(0, "127.0.0.1", resolveListen);
  });
  const address = server.address();
  if (address === null || typeof address === "string") throw new Error("The fake download server did not start");
  let context: BrowserContext | undefined;
  try {
    const launched = await launch(profilePath, options);
    test.skip(launched === null, "Microsoft Edge is not installed on this machine");
    if (launched === null) return;
    context = launched;
    const downloads: Download[] = [];
    const watch = (page: Page): void => {
      trace(`page watched ${page.url()}`);
      page.on("close", () => trace(`page closed ${page.url()}`));
      page.on("download", (file) => {
        trace(`download ${file.suggestedFilename()}`);
        downloads.push(file);
      });
    };
    context.on("console", (message) => {
      if (message.text().includes("XDWL542")) trace(`console ${message.text()}`);
    });
    context.pages().forEach(watch);
    context.on("page", watch);
    const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
    await listening(worker);
    await run({
      context,
      extensionHost: new URL(worker.url()).host,
      port: address.port,
      zipRequests: () => zipRequests,
      downloads,
    });
  } finally {
    await context?.close();
    await new Promise<void>((resolveClose, rejectClose) => {
      server.close((error) => (error ? rejectClose(error) : resolveClose()));
    });
    await rm(profilePath, { recursive: true, force: true });
  }
}

async function realClick(page: Page): Promise<void> {
  const link = page.getByRole("link", { name: "ZIP" });
  await link.scrollIntoViewIfNeeded();
  const box = await link.boundingBox();
  if (box === null) throw new Error("The ZIP link has no box");
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
}

async function openPage(rig: Rig): Promise<Page> {
  const page = await rig.context.newPage();
  await page.goto(`http://127.0.0.1:${String(rig.port)}`);
  return page;
}

// Tabs that the click on this page left open. A browser may open tabs of its own (Edge does), so only the tabs this page opened count.
async function leftOver(rig: Rig, page: Page): Promise<Page[]> {
  const opened = await Promise.all(rig.context.pages().map(async (open) => ((await open.opener()) === page ? open : null)));
  return opened.filter((open): open is Page => open !== null);
}

const browsers: Array<{ name: string; channel: Options["channel"] | null; why: string }> = [
  { name: "Chrome", channel: "chromium", why: "" },
  { name: "Edge", channel: "msedge", why: "" },
  { name: "Firefox", channel: null, why: "Playwright cannot load a WebExtension into Firefox" },
];

for (const browser of browsers) {
  test.describe(browser.name, () => {
    test("a real click on target=_blank is caught once", async () => {
      test.skip(browser.channel === null, browser.why);
      await withRig({ channel: browser.channel ?? "chromium", blockPopups: false }, async (rig) => {
        const page = await openPage(rig);
        const opened = rig.context.waitForEvent("page");
        trace("click");
        await realClick(page);
        const popup = await opened;
        trace(`popup opened ${popup.url()} closed=${String(popup.isClosed())}`);
        await popup.waitForEvent("close");
        trace("popup close awaited");
        await expect.poll(() => rig.downloads.length).toBe(1);
        trace("download counted");
        expect(await rig.downloads[0]?.failure()).toBeNull();
        expect(rig.downloads[0]?.suggestedFilename()).toBe("sample.zip");
        const counter = await rig.context.newPage();
        await counter.goto(`chrome-extension://${rig.extensionHost}/popup/index.html`);
        await expect(counter.getByRole("status")).toHaveText("Đã bắt được 1 download");
        await counter.close();
        // The three rows of the ticket: tabs, requests, files.
        expect(await leftOver(rig, page)).toEqual([]);
        expect(rig.zipRequests()).toBe(1);
        expect(rig.downloads).toHaveLength(1);
      });
    });

    test("with pop-ups blocked the click gives one file or a message, never two", async () => {
      test.skip(browser.channel === null, browser.why);
      await withRig({ channel: browser.channel ?? "chromium", blockPopups: true }, async (rig) => {
        const page = await openPage(rig);
        await realClick(page);
        await expect.poll(() => rig.downloads.length + rig.zipRequests()).toBeGreaterThan(0);
        const counter = await rig.context.newPage();
        await counter.goto(`chrome-extension://${rig.extensionHost}/popup/index.html`);
        await expect(counter.getByRole("status")).toBeVisible();
        expect(rig.downloads.length).toBeLessThanOrEqual(1);
        expect(rig.zipRequests()).toBeLessThanOrEqual(1);
        expect(await leftOver(rig, page)).toEqual([]);
      });
    });
  });
}
