import { createServer, type ServerResponse } from "node:http";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { relative, resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";

const require = createRequire(import.meta.url);
const axePath = require.resolve("axe-core/axe.min.js");
const root = resolve("dist/preview");
const AXE_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

interface HeldWindow extends Window {
  __xdlShadow?: ShadowRoot;
  axe?: {
    run(node: Element, options: { runOnly: { type: "tag"; values: string[] } }): Promise<{ violations: Array<{ id: string }> }>;
  };
}

function send(response: ServerResponse, status: number, body: Buffer | string, type: string): void {
  response.writeHead(status, { "content-type": type });
  response.end(body);
}

async function withPreview(run: (url: string) => Promise<void>): Promise<void> {
  const server = createServer((request, response) => {
    const name = (request.url ?? "/").split("?")[0] ?? "/";
    const relativeName = name === "/" ? "index.html" : name.replace(/^\/+/, "");
    const file = resolve(root, relativeName);
    if (relative(root, file).startsWith("..")) {
      send(response, 403, "", "text/plain");
      return;
    }
    void readFile(file).then(
      (body) => send(response, 200, body, file.endsWith(".js") ? "text/javascript; charset=utf-8" : "text/html; charset=utf-8"),
      () => send(response, 404, "", "text/plain"),
    );
  });
  await new Promise<void>((resolveListen, rejectListen) => {
    server.once("error", rejectListen);
    server.listen(0, "127.0.0.1", resolveListen);
  });
  const address = server.address();
  if (address === null || typeof address === "string") throw new Error("preview server");
  try {
    await run(`http://127.0.0.1:${String(address.port)}`);
  } finally {
    await new Promise<void>((resolveClose, rejectClose) => {
      server.close((error) => (error ? rejectClose(error) : resolveClose()));
    });
  }
}

async function text(page: Page): Promise<string> {
  return page.evaluate(() => (window as HeldWindow).__xdlShadow?.textContent ?? "");
}

async function place(page: Page, viewport: number, width: number): Promise<void> {
  const box = await page.locator("#xdl-caught").boundingBox();
  if (box === null) throw new Error("missing notice");
  expect(box.y).toBeGreaterThanOrEqual(10);
  expect(box.y).toBeLessThanOrEqual(16);
  expect(Math.abs(box.width - width)).toBeLessThanOrEqual(2);
  expect(Math.abs(box.x + box.width - (viewport - 12))).toBeLessThanOrEqual(2);
}

async function focusLabel(page: Page, label: string): Promise<void> {
  for (let step = 0; step < 8; step += 1) {
    const found = await page.evaluate((name) => {
      const active = (window as HeldWindow).__xdlShadow?.activeElement;
      return active?.textContent === name;
    }, label);
    if (found) return;
    await page.keyboard.press("Tab");
  }
  throw new Error(label);
}

async function axeFaults(page: Page): Promise<string[]> {
  await page.addScriptTag({ path: axePath });
  return page.evaluate(async (tags) => {
    const found = axeTarget();
    if (found === null) return ["missing"];
    const host = cloneNotice(found.shadow, found.notice);
    const result = await found.axe.run(host, { runOnly: { type: "tag", values: tags } });
    host.remove();
    return result.violations.map((fault) => fault.id);

    function axeTarget(): { shadow: ShadowRoot; notice: Element; axe: NonNullable<HeldWindow["axe"]> } | null {
      const shadow = (window as HeldWindow).__xdlShadow;
      const axe = (window as HeldWindow).axe;
      const notice = shadow?.querySelector(".notice") ?? null;
      if (shadow === undefined || notice === null || axe === undefined) return null;
      return { shadow, notice, axe };
    }

    function cloneNotice(shadow: ShadowRoot, notice: Element): HTMLElement {
      const host = document.createElement("div");
      host.id = "axe-host";
      host.lang = document.documentElement.lang || "vi";
      const scheme = document.querySelector("#xdl-caught")?.getAttribute("data-mantine-color-scheme") ?? "light";
      host.setAttribute("data-mantine-color-scheme", scheme);
      const style = document.createElement("style");
      const sheet = shadow.querySelector("style")?.textContent ?? "";
      style.textContent = sheet.replaceAll(":host", "#axe-host");
      host.append(style, notice.cloneNode(true));
      document.body.append(host);
      return host;
    }
  }, AXE_TAGS);
}

test("AC1 the notice matches V68 on a computer and a phone, light and dark", async ({ page }) => {
  await withPreview(async (url) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`${url}/?lang=vi&scheme=light&stay=1`);
    expect(await text(page)).toContain("Đang tải bằng app");
    expect(await text(page)).toContain("Xem");
    expect(await text(page)).toContain("Để trình duyệt tải");
    expect(await text(page)).toContain("node-v24.11.0-x64.msi · 31 MB");
    await place(page, 1440, 370);

    await page.setViewportSize({ width: 390, height: 844 });
    await place(page, 390, 366);

    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`${url}/?lang=en&scheme=dark&stay=1`);
    expect(await text(page)).toContain("Downloading with the app");
    expect(await text(page)).toContain("View");
    expect(await text(page)).toContain("Let the browser do it");
    await place(page, 1440, 370);

    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`${url}/?lang=en&scheme=dark&stay=1`);
    await place(page, 390, 366);
    expect(await text(page)).toContain("Downloading with the app");
  });
});

test("AC2 the hand-back control still works two seconds after the notice opens", async ({ page }) => {
  await withPreview(async (url) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`${url}/?lang=vi&scheme=light&stay=1`);
    await page.waitForTimeout(2_000);
    await focusLabel(page, "Để trình duyệt tải");
    await page.keyboard.press("Enter");
    await expect.poll(async () => page.locator("html").getAttribute("data-browser")).toBe("dl_sample");
  });
});

test("AC3 an unreachable app keeps the notice, locks hand-back, and leaves Xem active", async ({ page }) => {
  await withPreview(async (url) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`${url}/?lang=vi&scheme=light&lost=1&stay=1`);
    expect(await text(page)).toContain("App không liên lạc được. Không mất gì; thao tác cần app tạm khóa.");
    const disabled = await page.evaluate(() => {
      const buttons = [...((window as HeldWindow).__xdlShadow?.querySelectorAll("button") ?? [])];
      const browser = buttons.find((button) => button.textContent === "Để trình duyệt tải");
      return browser instanceof HTMLButtonElement ? browser.disabled : true;
    });
    expect(disabled).toBe(true);
    await focusLabel(page, "Xem");
    await page.keyboard.press("Enter");
    await expect.poll(async () => page.locator("html").getAttribute("data-view")).toBe("dl_sample");
    await page.keyboard.press("Tab");
    const landed = await page.evaluate(() => (window as HeldWindow).__xdlShadow?.activeElement?.textContent ?? "");
    expect(landed).not.toBe("Để trình duyệt tải");
  });
});

test("AC4 keyboard reaches each control in order and axe reports no faults", async ({ page }) => {
  await withPreview(async (url) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`${url}/?lang=vi&scheme=light&stay=1`);
    await focusLabel(page, "Xem");
    await page.keyboard.press("Enter");
    await focusLabel(page, "Để trình duyệt tải");
    await page.keyboard.press("Enter");
    await expect.poll(async () => page.locator("html").getAttribute("data-view")).toBe("dl_sample");
    await expect.poll(async () => page.locator("html").getAttribute("data-browser")).toBe("dl_sample");
    expect(await axeFaults(page)).toEqual([]);

    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`${url}/?lang=en&scheme=dark&stay=1`);
    expect(await axeFaults(page)).toEqual([]);
  });
});
