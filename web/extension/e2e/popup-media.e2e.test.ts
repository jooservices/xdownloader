import { createServer, type Server } from "node:http";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { extname, relative, resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";

const require = createRequire(import.meta.url);
const distRoot = resolve("dist/chrome-mv3");
const axeScript = require.resolve("axe-core/axe.min.js");

const MIME: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
};

interface MediaEntry {
  kind: "file" | "hls" | "dash";
  url: string;
  title: string;
  height?: number;
  size?: number;
  protected: boolean;
  audio?: boolean;
}

interface MockState {
  online: boolean;
  capabilities: string[];
  media: MediaEntry[];
  imageCount: number;
  policy: Record<string, unknown>;
  calls: Array<{ method: string; path: string; body: unknown; headers: [string, string][] }>;
  openedTabs: string[];
}

interface MediaPopupWindow extends Window {
  __xdlMedia?: MockState;
  axe?: {
    run(
      node: Element,
      options: { runOnly: { type: "tag"; values: string[] } },
    ): Promise<{ violations: Array<{ id: string; nodes: Array<{ html: string }> }> }>;
  };
}

const DESIGN_MEDIA: MediaEntry[] = [
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/tears_of_steel_1080p.mov", title: "Tears of Steel", height: 1080, size: 738_000_000, protected: false },
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/tears_of_steel_trailer_720p.mov", title: "Tears of Steel, trailer", height: 720, size: 41_000_000, protected: false },
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/score.flac", title: "score.flac", size: 212_000_000, protected: false, audio: true },
];

async function startDistServer(): Promise<{ server: Server; url: string }> {
  const server = createServer((req, res) => {
    const clean = (req.url ?? "/").split("?")[0] ?? "/";
    const file = resolve(distRoot, clean.replace(/^\/+/, "") || "popup/index.html");
    if (relative(distRoot, file).startsWith("..")) {
      res.writeHead(403).end();
      return;
    }
    void readFile(file).then(
      (data) => {
        res.writeHead(200, { "content-type": MIME[extname(file)] ?? "application/octet-stream" });
        res.end(data);
      },
      () => {
        res.writeHead(404).end();
      },
    );
  });
  await new Promise<void>((done, fail) => {
    server.once("error", fail);
    server.listen(0, "127.0.0.1", done);
  });
  const addr = server.address();
  if (addr === null || typeof addr === "string") throw new Error("server failed to bind");
  return { server, url: `http://127.0.0.1:${String(addr.port)}/popup/index.html?view=media` };
}

async function stopServer(server: Server): Promise<void> {
  await new Promise<void>((done, fail) => {
    server.close((err) => (err ? fail(err) : done()));
  });
}

async function seedChrome(
  page: Page,
  options: { media?: MediaEntry[]; imageCount?: number; capabilities?: string[]; lang?: string } = {},
): Promise<void> {
  const init = {
    media: options.media ?? DESIGN_MEDIA,
    imageCount: options.imageCount ?? 48,
    capabilities: options.capabilities ?? ["system.open", "media.streams"],
    lang: options.lang ?? "vi",
  };
  await page.addInitScript((cfg) => {
    const state: MockState = {
      online: true,
      capabilities: cfg.capabilities,
      media: cfg.media,
      imageCount: cfg.imageCount,
      policy: {
        enabled: true,
        types: ["zip", "mp4", "flac"],
        min_bytes: 512_000,
        skip_sites: [],
        hidden_button_sites: [],
        bypass_key: "alt",
        private_windows: false,
        take_inline: false,
        clipboard: false,
        update_rules: false,
        site_rules: [],
        revision: 3,
      },
      calls: [],
      openedTabs: [],
    };
    const handlers: Array<(msg: Record<string, unknown>) => void> = [];
    const push = (msg: Record<string, unknown>) => handlers.forEach((fn) => fn(msg));
    const handleCall = (msg: Record<string, unknown>): unknown => {
      const method = String(msg.method);
      const path = String(msg.path);
      const headers = (msg.headers ?? []) as [string, string][];
      state.calls.push({ method, path, body: msg.body, headers });
      switch (`${method} ${path}`) {
        case "GET /capture-policy": return state.policy;
        case "GET /capabilities": return { version: "0.1.0", api: "v1", modules: [], capabilities: state.capabilities, conflicts: [], local: true };
        case "GET /health": return { status: "ok" };
        case "PATCH /capture-policy":
          state.policy = { ...state.policy, ...(msg.body as Record<string, unknown>), revision: Number(state.policy.revision) + 1 };
          return state.policy;
        case "POST /captures": return { id: "cap_1", state: "waiting", download_id: "dl_1", reason: null };
        case "POST /resolutions": return { id: "res_99", state: "running", title: null, items: [], failure: null };
        case "POST /link-checks": return [];
        default: return {};
      }
    };
    const port = {
      onMessage: { addListener: (fn: (msg: Record<string, unknown>) => void) => handlers.push(fn) },
      onDisconnect: { addListener: () => undefined },
      postMessage: (msg: Record<string, unknown>) => {
        if (msg.type === "hello") queueMicrotask(() => push({ type: "hello", version: 1, engine: "test", port: 17480 }));
        if (msg.type === "call") {
          queueMicrotask(() => {
            if (!state.online) push({ type: "fail", id: msg.id, code: "engine.not_started" });
            else push({ type: "reply", id: msg.id, status: 200, body: handleCall(msg) });
          });
        }
      },
    };
    const images = Array.from({ length: state.imageCount }, (_, idx) => ({ url: `https://media.xiph.org/img/${idx + 1}.jpg` }));
    Object.defineProperty(window, "chrome", {
      configurable: true,
      value: {
        runtime: {
          connectNative: () => port,
          sendMessage: async (msg: { type?: string }) =>
            msg?.type === "tab-media" ? { media: state.media } : { origin: "http://127.0.0.1:17480" },
        },
        tabs: {
          query: async (q?: { active?: boolean }) =>
            q?.active
              ? [{ id: 12, url: "https://media.xiph.org/tearsofsteel/", incognito: false }]
              : [
                  { id: 12, url: "https://media.xiph.org/tearsofsteel/", incognito: false },
                  { id: 13, url: "https://example.org/files", incognito: false },
                ],
          create: async (opts: { url: string }) => {
            state.openedTabs.push(opts.url);
            return { id: 20 };
          },
          sendMessage: async (_tabId: number, query: { type?: string; what?: string }) => {
            if (query?.what === "images") return { images, title: "Tears of Steel" };
            if (query?.what === "media") return { media: [] };
            return { html: "<!doctype html><html><body><a href='https://media.xiph.org/archive.zip'>zip</a></body></html>" };
          },
        },
        permissions: { contains: async () => true, request: async () => true },
        storage: {
          session: { get: async () => ({}) },
          local: { get: async () => ({}), set: async () => undefined },
          onChanged: { addListener: () => undefined },
        },
        downloads: { download: async () => 1 },
        action: { setBadgeText: async () => undefined },
        i18n: { getUILanguage: () => cfg.lang },
      },
    });
    (window as MediaPopupWindow).__xdlMedia = state;
  }, init);
}

test("AC1 V66 equals the design at 1440 px and 390 px in light and dark", async ({ page }) => {
  const { server, url } = await startDistServer();
  try {
    await seedChrome(page);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: "light" });
    await page.goto(url);

    await expect(page.getByRole("heading", { level: 1, name: "xDownloader" })).toBeVisible();
    await expect(page.getByRole("switch", { name: "Bắt link trên trang này" })).toHaveAttribute("aria-checked", "true");
    await expect(page.getByRole("heading", { level: 2, name: "3 media trên trang này" })).toBeVisible();

    const rows = page.locator(".media-list .media-row");
    await expect(rows).toHaveCount(3);
    await expect(rows.nth(0)).toContainText("Tears of Steel1080p · 738 MBTải");
    await expect(rows.nth(0).locator(".media-icon")).toHaveAttribute("data-kind", "video");
    await expect(rows.nth(1)).toContainText("Tears of Steel, trailer720p · 41 MBTải");
    await expect(rows.nth(1).locator(".media-icon")).toHaveAttribute("data-kind", "video");
    await expect(rows.nth(2)).toContainText("score.flac212 MBTải");
    await expect(rows.nth(2).locator(".media-icon")).toHaveAttribute("data-kind", "audio");

    await expect(page.locator(".media-images-row")).toContainText("48 ảnh, gồm cả bộ sưu tậpCuộn hết trang để thấy thêmChọn ảnh");
    await expect(page.getByRole("button", { name: "Mọi link trên trang" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Từ mọi tab" })).toBeVisible();

    const desktopWidth = await page.locator("main.popup-media").evaluate((el) => Math.round(el.getBoundingClientRect().width));
    expect(desktopWidth).toBe(370);
    const lightBg = await page.locator("main.popup-media").evaluate((el) => getComputedStyle(el).backgroundColor);

    await page.emulateMedia({ colorScheme: "dark" });
    await expect(page.locator("html")).toHaveAttribute("data-mantine-color-scheme", "dark");
    const darkBg = await page.locator("main.popup-media").evaluate((el) => getComputedStyle(el).backgroundColor);
    expect(darkBg).not.toBe(lightBg);

    await page.setViewportSize({ width: 390, height: 844 });
    const phoneWidth = await page.locator("main.popup-media").evaluate((el) => Math.round(el.getBoundingClientRect().width));
    expect(phoneWidth).toBe(340);
    const touchBox = await page.getByRole("button", { name: "Tải Tears of Steel", exact: true }).boundingBox();
    expect(touchBox?.width).toBeGreaterThanOrEqual(44);
    expect(touchBox?.height).toBeGreaterThanOrEqual(44);
  } finally {
    await stopServer(server);
  }
});

test("AC2 shows video 1080p 738 MB and sound file, dispatches captures/resolutions, and enforces capabilities and DRM", async ({ page }) => {
  const { server, url } = await startDistServer();
  try {
    await seedChrome(page, {
      media: [
        { kind: "file", url: "https://media.xiph.org/film.mp4", title: "Tears of Steel", height: 1080, size: 738_000_000, protected: false },
        { kind: "file", url: "https://media.xiph.org/score.flac", title: "score.flac", size: 212_000_000, protected: false, audio: true },
        { kind: "hls", url: "https://media.xiph.org/stream/master.m3u8", title: "Live stream", protected: false },
        { kind: "dash", url: "https://media.xiph.org/drm/manifest.mpd", title: "Protected Movie", protected: true },
      ],
      capabilities: ["system.open", "media.streams"],
    });
    await page.goto(url);

    const rows = page.locator(".media-list .media-row");
    await expect(rows).toHaveCount(4);
    await expect(rows.nth(0)).toContainText("Tears of Steel");
    await expect(rows.nth(0)).toContainText("1080p · 738 MB");
    await expect(rows.nth(1)).toContainText("score.flac");
    await expect(rows.nth(1)).toContainText("212 MB");
    await expect(rows.nth(1).locator(".media-icon")).toHaveAttribute("data-kind", "audio");
    await expect(rows.nth(3)).toContainText("Video có bảo vệ, không tải được");
    await expect(rows.nth(3).locator("button")).toHaveCount(0);

    await page.getByRole("button", { name: "Tải Tears of Steel" }).click();
    await expect.poll(() => page.evaluate(() => (window as MediaPopupWindow).__xdlMedia?.calls.some((c) => c.method === "POST" && c.path === "/captures"))).toBe(true);

    await page.getByRole("button", { name: "Tải Live stream" }).click();
    await expect.poll(() => page.evaluate(() => (window as MediaPopupWindow).__xdlMedia?.openedTabs)).toContain(
      "http://127.0.0.1:17480/downloads/add/quality?id=res_99",
    );

    await page.getByRole("button", { name: "Chọn ảnh" }).click();
    await expect.poll(() => page.evaluate(() => (window as MediaPopupWindow).__xdlMedia?.openedTabs)).toContain(
      "http://127.0.0.1:17480/downloads/add/files?id=res_99",
    );

    // Without media.streams capability, HLS shows the unsupported copy with no button.
    await page.evaluate(() => {
      const state = (window as MediaPopupWindow).__xdlMedia;
      if (state !== undefined) state.capabilities = ["system.open"];
    });
    await expect(rows.nth(2)).toContainText("Chưa hỗ trợ loại video này", { timeout: 8_000 });
    await expect(rows.nth(2).locator("button")).toHaveCount(0);
  } finally {
    await stopServer(server);
  }
});

test("AC3 detects stopped engine after 5 s, disables engine actions, keeps Mở app active and preserves the list", async ({ page }) => {
  const { server, url } = await startDistServer();
  try {
    await seedChrome(page);
    await page.goto(url);
    await expect(page.getByText("Tears of Steel", { exact: true })).toBeVisible();

    await page.evaluate(() => {
      const state = (window as MediaPopupWindow).__xdlMedia;
      if (state !== undefined) state.online = false;
    });

    await expect(page.getByRole("alert")).toContainText("Không thể kết nối tới app", { timeout: 8_000 });
    await expect(page.getByText("Tears of Steel", { exact: true })).toBeVisible();
    await expect(page.getByRole("switch", { name: "Bắt link trên trang này" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Tải Tears of Steel", exact: true })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Chọn ảnh" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Mọi link trên trang" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Từ mọi tab" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Mở app" })).toBeEnabled();

    await page.evaluate(() => {
      const state = (window as MediaPopupWindow).__xdlMedia;
      if (state !== undefined) state.online = true;
    });
    await page.getByRole("button", { name: "Mở app" }).click();
    await expect.poll(() => page.evaluate(() => (window as MediaPopupWindow).__xdlMedia?.openedTabs)).toContain("http://127.0.0.1:17480/");
  } finally {
    await stopServer(server);
  }
});

test("AC4 keyboard reaches every control in reading order with visible focus and real axe WCAG 2.2 AA reports 0 faults", async ({ page }) => {
  const { server, url } = await startDistServer();
  try {
    await seedChrome(page);
    await page.goto(url);
    await expect(page.getByText("Tears of Steel", { exact: true })).toBeVisible();
    await page.addScriptTag({ path: axeScript });

    const order = [
      "Bắt link trên trang này",
      "Tải Tears of Steel",
      "Tải Tears of Steel, trailer",
      "Tải score.flac",
      "Chọn ảnh",
      "Mọi link trên trang",
      "Từ mọi tab",
    ];
    for (const name of order) {
      await page.keyboard.press("Tab");
      const focused = page.locator(":focus");
      await expect(focused).toHaveAccessibleName(name);
      const outline = await focused.evaluate((el) => getComputedStyle(el).outlineStyle);
      expect(outline).not.toBe("none");
    }

    await page.keyboard.press("Enter");
    await expect.poll(() => page.evaluate(() => (window as MediaPopupWindow).__xdlMedia?.openedTabs)).toContain(
      "http://127.0.0.1:17480/downloads/add/files?id=res_99",
    );

    const violations = await page.evaluate(async () => {
      const report = await (window as MediaPopupWindow).axe?.run(document.body, {
        runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] },
      });
      return report?.violations.map((v) => v.id) ?? ["axe-missing"];
    });
    expect(violations).toEqual([]);
  } finally {
    await stopServer(server);
  }
});
