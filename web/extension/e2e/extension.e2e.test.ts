import { createServer } from "node:http";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test as base, chromium, type BrowserContext } from "@playwright/test";

import { readyWorker } from "./worker.ts";

const extensionPath = resolve("dist/chrome-mv3");

interface Extension {
  context: BrowserContext;
  extensionHost: string;
  port: number;
}

async function withExtension(run: (extension: Extension) => Promise<void>): Promise<void> {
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
      args: [`--disable-extensions-except=${extensionPath}`, `--load-extension=${extensionPath}`],
    });
    const worker = await readyWorker(context);
    await run({ context, extensionHost: new URL(worker.url()).host, port: address.port });
  } finally {
    await context?.close();
    await new Promise<void>((resolveClose, rejectClose) => {
      server.close((error) => (error ? rejectClose(error) : resolveClose()));
    });
    await rm(profilePath, { recursive: true, force: true });
  }
}

// The browser launch and the wait for the worker are set-up of the rig, not behaviour under test. On a Windows runner with a busy disk
// they can take 20 s, so they run in a fixture without a time limit and do not use the 30 s of the test.
const test = base.extend<{ extension: Extension }>({
  extension: [
    async ({}, use) => {
      await withExtension(use);
    },
    { timeout: 0 },
  ],
});

async function clickZip(context: BrowserContext, port: number): Promise<void> {
  const page = await context.newPage();
  await page.goto(`http://127.0.0.1:${String(port)}`);
  const download = page.waitForEvent("download");
  await page.getByRole("link", { name: "ZIP" }).click();
  await download;
}

test("AC1 integration: one click on a ZIP is seen once", async ({ extension: { context, extensionHost, port } }) => {
  await clickZip(context, port);
  const popup = await context.newPage();
  await popup.goto(`chrome-extension://${extensionHost}/popup/index.html`);
  await expect(popup.getByRole("status")).toHaveText("Đã bắt được 1 download");
});

test("AC2 integration: a browser without proxy catches a ZIP and explains the missing feature", async ({
  extension: { context, extensionHost, port },
}) => {
  await clickZip(context, port);
  const options = await context.newPage();
  await options.goto(`chrome-extension://${extensionHost}/options/index.html`);
  await expect(options.getByRole("status")).toHaveText("Đi theo proxyKhông khả dụng trong trình duyệt này");
});

test("XDWL-258 AC2 integration: without engine and host the browser downloads the file and opens nothing", async ({
  extension: { context, port },
}) => {
  const page = await context.newPage();
  await page.goto(`http://127.0.0.1:${String(port)}`);
  const pages = context.pages().length;
  const download = page.waitForEvent("download");
  await page.getByRole("link", { name: "ZIP" }).click();
  const file = await download;
  expect(await file.failure()).toBeNull();
  expect(context.pages()).toHaveLength(pages);
});
