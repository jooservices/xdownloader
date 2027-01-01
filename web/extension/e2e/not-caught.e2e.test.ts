import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { relative, resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";

const require = createRequire(import.meta.url);
const root = resolve("dist/chrome-mv3");
const axePath = require.resolve("axe-core/axe.min.js");

interface MissedRow {
  at: string;
  link: string;
  page: string;
  name: string;
  site: string;
  reason: string;
}

interface FakeState {
  policy: Record<string, unknown>;
  misses: MissedRow[];
  engineOff: MissedRow[];
  online: boolean;
}

interface PopupWindow extends Window {
  __xdlTest?: FakeState;
  axe?: { run(node: Element, options: { runOnly: { type: "tag"; values: string[] } }): Promise<{ violations: Array<{ id: string }> }> };
}

function sendFile(status: number, body: Buffer | string, type: string, response: import("node:http").ServerResponse): void {
  response.writeHead(status, { "content-type": type });
  response.end(body);
}

async function withPopup(run: (url: string) => Promise<void>): Promise<void> {
  const server = createServer((request, response) => {
    const requested = (request.url ?? "/").split("?")[0] ?? "/";
    const path = resolve(root, requested.replace(/^\/+/, "") || "popup/index.html");
    if (relative(root, path).startsWith("..")) {
      sendFile(403, "", "text/plain", response);
      return;
    }
    void readFile(path).then(
      (body) => {
        const type = path.endsWith(".js") ? "text/javascript; charset=utf-8" : path.endsWith(".css") ? "text/css; charset=utf-8" : "text/html; charset=utf-8";
        sendFile(200, body, type, response);
      },
      () => sendFile(404, "", "text/plain", response),
    );
  });
  await new Promise<void>((resolveListen, rejectListen) => {
    server.once("error", rejectListen);
    server.listen(0, "127.0.0.1", resolveListen);
  });
  const address = server.address();
  if (address === null || typeof address === "string") throw new Error("popup server did not start");
  const port = address.port;
  try {
    await run(`http://127.0.0.1:${String(port)}/popup/index.html`);
  } finally {
    await new Promise<void>((resolveClose, rejectClose) => {
      server.close((error) => (error ? rejectClose(error) : resolveClose()));
    });
  }
}

async function installFakeChrome(page: Page, engineOff: MissedRow[] = []): Promise<void> {
  const policy = {
    enabled: true,
    types: ["zip"],
    min_bytes: 512_000,
    skip_sites: ["bank.test"],
    hidden_button_sites: [],
    bypass_key: "alt",
    private_windows: false,
    take_inline: false,
    clipboard: false,
    update_rules: false,
    site_rules: [],
    revision: 7,
  };
  const misses: MissedRow[] = [
    { at: "2026-12-31T00:02:00.000Z", link: "https://files.test/check.zip", page: "https://files.test/", name: "tai-lieu.zip", site: "files.test", reason: "human_check" },
    { at: "2026-12-31T00:01:00.000Z", link: "https://bank.test/invoice.pdf", page: "https://bank.test/", name: "hoa-don-12.pdf", site: "bank.test", reason: "site" },
    { at: "2026-12-31T00:00:00.000Z", link: "https://files.test/icon.zip", page: "https://files.test/", name: "icon.zip", site: "files.test", reason: "small" },
    { at: "2026-12-30T23:59:00.000Z", link: "https://files.test/report.docx", page: "https://files.test/", name: "bao-cao.docx", site: "files.test", reason: "key" },
  ];
  await page.addInitScript(({ initialPolicy, initialMisses, initialEngineOff }) => {
    const state = { policy: initialPolicy, misses: initialMisses, engineOff: initialEngineOff, online: true };
    const messageListeners: Array<(message: Record<string, unknown>) => void> = [];
    const policyKey = "capture_missed_engine_off";
    const port = {
      onMessage: { addListener: (listener: (message: Record<string, unknown>) => void) => messageListeners.push(listener) },
      onDisconnect: { addListener: (_listener: () => void) => undefined },
      postMessage(message: Record<string, unknown>) {
        if (message.type === "hello") {
          queueMicrotask(() => messageListeners.forEach((listener) => listener({ type: "hello", version: 1, engine: "test", port: 17480 })));
          return;
        }
        if (message.type !== "call") return;
        queueMicrotask(() => {
          const id = message.id;
          if (!state.online) {
            messageListeners.forEach((listener) => listener({ type: "fail", id, code: "engine.not_started" }));
            return;
          }
          const path = message.path;
          const method = message.method;
          let body: unknown;
          if (method === "GET" && path === "/capture-policy") body = state.policy;
          else if (method === "GET" && path === "/captures/missed?minutes=10") body = state.misses;
          else if (method === "GET" && path === "/health") body = { status: "ok" };
          else if (method === "PATCH" && path === "/capture-policy") {
            state.policy = { ...state.policy, ...(message.body as Record<string, unknown>), revision: Number(state.policy.revision) + 1 };
            body = state.policy;
          } else if (method === "POST" && path === "/captures") body = { id: "cap_1", state: "waiting", download_id: "dl_1", reason: null };
          else body = {};
          messageListeners.forEach((listener) => listener({ type: "reply", id, status: 200, body }));
        });
      },
    };
    const chromeMock = {
      runtime: {
        connectNative: (_host: string) => port,
        sendMessage: async (_message: unknown) => ({ origin: "http://127.0.0.1:17480" }),
        openOptionsPage: async () => undefined,
      },
      tabs: {
        query: async () => [{ id: 4, url: "https://bank.test/inbox", incognito: false }],
        create: async (_options: { url: string }) => ({ id: 8 }),
      },
      storage: {
        session: { get: async () => ({ [policyKey]: state.engineOff }) },
        local: { get: async () => ({}), set: async (_items: Record<string, unknown>) => undefined },
        onChanged: { addListener: (_listener: unknown) => undefined },
      },
      downloads: { download: async (_options: { url: string }) => 1 },
      action: { setBadgeText: async (_options: unknown) => undefined },
      i18n: { getUILanguage: () => "vi" },
    };
    Object.defineProperty(window, "chrome", { configurable: true, value: chromeMock });
    (window as PopupWindow).__xdlTest = state;
  }, { initialPolicy: policy, initialMisses: misses, initialEngineOff: engineOff });
}

test("AC1 V69 shows the designed rows at desktop and phone sizes in light and dark", async ({ page }) => {
  await withPopup(async (url) => {
    await installFakeChrome(page);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: "light" });
    await page.goto(url);
    await expect(page.getByRole("heading", { name: "Không bắt trong 10 phút qua" })).toBeVisible();
    await expect(page.locator(".missed-row")).toHaveCount(4);
    await expect(page.locator(".missed-row").nth(0)).toContainText("tai-lieu.zipTrang đòi xác minh người thậtMở để xác minh");
    await expect(page.locator(".missed-row").nth(1)).toContainText("hoa-don-12.pdfTrang này trong danh sách bỏ quaBắt trang này");
    await expect(page.locator(".missed-row").nth(2)).toContainText("icon.zipNhỏ hơn mức 512 KBĐổi mức");
    await expect(page.locator(".missed-row").nth(3)).toContainText("bao-cao.docxBạn giữ phím Alt khi bấmTải bằng app");
    expect(await page.locator("main").evaluate((node) => node.getBoundingClientRect().width)).toBe(370);

    await page.setViewportSize({ width: 390, height: 844 });
    expect(await page.locator("main").evaluate((node) => node.getBoundingClientRect().width)).toBe(340);
    await page.emulateMedia({ colorScheme: "dark" });
    await expect(page.locator("html")).toHaveAttribute("data-mantine-color-scheme", "dark");
  });
});

test("AC2 choosing Bắt trang này removes the site from the one capture policy", async ({ page }) => {
  await withPopup(async (url) => {
    await installFakeChrome(page);
    await page.goto(url);
    await page.getByRole("button", { name: "Bắt trang này" }).click();
    await expect.poll(() => page.evaluate(() => (window as PopupWindow).__xdlTest?.policy.skip_sites)).toEqual([]);
    await expect(page.getByRole("switch", { name: "Bắt link trên trang này" })).toHaveAttribute("aria-checked", "true");
  });
});

test("AC3 a lost app disables engine actions while keeping Mở app available", async ({ page }) => {
  await withPopup(async (url) => {
    const engineOff: MissedRow[] = [{
      at: "2026-12-31T00:03:00.000Z",
      link: "https://files.test/offline.zip",
      page: "https://files.test/",
      name: "offline.zip",
      site: "files.test",
      reason: "engine_off",
    }];
    await installFakeChrome(page, engineOff);
    await page.goto(url);
    await expect(page.getByText("offline.zip")).toBeVisible();
    await page.evaluate(() => { const state = (window as PopupWindow).__xdlTest; if (state !== undefined) state.online = false; });
    await expect(page.getByRole("alert")).toHaveText("Không thể kết nối tới app", { timeout: 8_000 });
    await expect(page.getByRole("switch", { name: "Bắt link trên trang này" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Đổi mức" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Mở app" })).toBeEnabled();
  });
});

test("AC4 keyboard reaches every action and axe reports no WCAG 2.2 AA faults", async ({ page }) => {
  await withPopup(async (url) => {
    await installFakeChrome(page);
    await page.goto(url);
    await page.addScriptTag({ path: axePath });
    const expected = ["Bắt link trên trang này", "Mở để xác minh", "Bắt trang này", "Đổi mức", "Tải bằng app"];
    for (const label of expected) {
      await page.keyboard.press("Tab");
      await expect(page.locator(":focus")).toHaveAccessibleName(label);
      await expect(page.locator(":focus")).toBeFocused();
    }
    const violations = await page.evaluate(async () => {
      const result = await (window as PopupWindow).axe?.run(document.body, {
        runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] },
      });
      return result?.violations.map((violation) => violation.id) ?? ["axe-missing"];
    });
    expect(violations).toEqual([]);
  });
});
