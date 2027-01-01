import { createServer } from "node:http";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test, chromium, type BrowserContext } from "@playwright/test";

import { readyWorker } from "./worker.ts";

const extensionPath = resolve("dist/chrome-mv3");
const t0 = Date.now();
const trace = (line: string): void => {
  console.log(`XDWL549 +${String(Date.now() - t0)}ms ${line}`);
};

async function withExtension(run: (context: BrowserContext, extensionHost: string, port: number) => Promise<void>): Promise<void> {
  const profilePath = await mkdtemp(join(tmpdir(), "xdownloader-extension-"));
  const server = createServer((request, response) => {
    if (request.url === "/") {
      response.writeHead(200, { "Content-Type": "text/html" });
      response.end('<a href="/sample.zip">ZIP</a>');
      return;
    }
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
    context = await chromium.launchPersistentContext(profilePath, {
      channel: "chromium",
      headless: true,
      args: [
        `--disable-extensions-except=${extensionPath}`,
        `--load-extension=${extensionPath}`,
        "--enable-logging=stderr",
        
      ],
    });
    trace("launched");
    context.on("console", (message) => {
      if (message.text().includes("XDWL549")) trace(`console ${message.text()}`);
    });
    const ctx = context;
    const watchdog = setInterval(() => {
      void (async () => {
        trace(`waiting: serviceWorkers=${String(ctx.serviceWorkers().length)} pages=${ctx.pages().map((p) => p.url()).join(",")}`);
        try {
          const probe = ctx.pages().find((p) => p.url() === "chrome://extensions") ?? (await ctx.newPage());
          if (probe.url() !== "chrome://extensions") await probe.goto("chrome://extensions");
          trace(`extensions ${await probe.evaluate(async () => JSON.stringify((await chrome.developerPrivate.getExtensionsInfo({})).map((e) => ({ s: e.state, v: e.views.map((v) => v.type) }))))}`);
        } catch (error) {
          trace(`probe failed ${String(error)}`);
        }
      })();
    }, 4000);
    const worker = await readyWorker(context);
    clearInterval(watchdog);
    trace("worker ready");
    await run(context, new URL(worker.url()).host, address.port);
  } finally {
    await context?.close();
    await new Promise<void>((resolveClose, rejectClose) => {
      server.close((error) => (error ? rejectClose(error) : resolveClose()));
    });
    await rm(profilePath, { recursive: true, force: true });
  }
}

async function clickZip(context: BrowserContext, port: number): Promise<void> {
  const page = await context.newPage();
  await page.goto(`http://127.0.0.1:${String(port)}`);
  const download = page.waitForEvent("download");
  trace("click");
  await page.getByRole("link", { name: "ZIP" }).click();
  await download;
  trace("download event");
}

test("AC1 integration: one click on a ZIP is seen once", async () => {
  await withExtension(async (context, extensionHost, port) => {
    await clickZip(context, port);
    const popup = await context.newPage();
    await popup.goto(`chrome-extension://${extensionHost}/popup/index.html`);
    trace("popup open");
    await expect(popup.getByRole("status")).toHaveText("Đã bắt được 1 download");
    trace("popup ok");
  });
});

test("AC2 integration: a browser without proxy catches a ZIP and explains the missing feature", async () => {
  await withExtension(async (context, extensionHost, port) => {
    await clickZip(context, port);
    const options = await context.newPage();
    await options.goto(`chrome-extension://${extensionHost}/options/index.html`);
    await expect(options.getByRole("status")).toHaveText("Đi theo proxyKhông khả dụng trong trình duyệt này");
  });
});

test("XDWL-258 AC2 integration: without engine and host the browser downloads the file and opens nothing", async () => {
  await withExtension(async (context, _extensionHost, port) => {
    const page = await context.newPage();
    await page.goto(`http://127.0.0.1:${String(port)}`);
    const pages = context.pages().length;
    const download = page.waitForEvent("download");
    await page.getByRole("link", { name: "ZIP" }).click();
    const file = await download;
    expect(await file.failure()).toBeNull();
    expect(context.pages()).toHaveLength(pages);
  });
});
