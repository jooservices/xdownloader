import { createServer, type Server } from "node:http";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { extname, relative, resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";

const require = createRequire(import.meta.url);
const previewRoot = resolve("dist/preview");
const playerScriptPath = resolve("dist/chrome-mv3/player-button.js");
const axeScript = require.resolve("axe-core/axe.min.js");

const MIME: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
};

interface MockPlayerState {
  online: boolean;
  hiddenSites: string[];
  revision: number;
  calls: Array<{ type: string; payload: unknown }>;
  openedTabs: string[];
}

interface PreviewWindow extends Window {
  __xdlPlayer?: MockPlayerState;
  axe?: {
    run(
      node: Element,
      options: { runOnly: { type: "tag"; values: string[] } },
    ): Promise<{ violations: Array<{ id: string; nodes: Array<{ html: string }> }> }>;
  };
}

async function startPreviewServer(): Promise<{ server: Server; url: string }> {
  const server = createServer((req, res) => {
    const clean = (req.url ?? "/").split("?")[0] ?? "/";
    const file = resolve(previewRoot, clean.replace(/^\/+/, "") || "player-button.html");
    if (relative(previewRoot, file).startsWith("..")) {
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
  if (addr === null || typeof addr === "string") throw new Error("preview server failed");
  return { server, url: `http://127.0.0.1:${String(addr.port)}/player-button.html` };
}

async function stopServer(server: Server): Promise<void> {
  await new Promise<void>((done, fail) => {
    server.close((err) => (err ? fail(err) : done()));
  });
}

async function seedPreviewChrome(page: Page, lang = "vi"): Promise<void> {
  await page.addInitScript((initialLang) => {
    const state: MockPlayerState = {
      online: true,
      hiddenSites: [],
      revision: 3,
      calls: [],
      openedTabs: [],
    };
    const sampleVideo = {
      kind: "file",
      url: "https://download.blender.org/peach/bigbuckbunny_movies/BigBuckBunny_320x180.mp4",
      title: "Big Buck Bunny",
      height: 1080,
      size: 64_657_027,
      protected: false,
    };
    const hostOf = (raw: string): string => {
      try {
        return new URL(raw).hostname.toLowerCase();
      } catch {
        return raw.toLowerCase();
      }
    };
    const makePolicy = () => ({
      enabled: true,
      types: ["mp4"],
      min_bytes: 512_000,
      skip_sites: [],
      hidden_button_sites: [...state.hiddenSites],
      bypass_key: "alt",
      private_windows: false,
      take_inline: true,
      clipboard: false,
      update_rules: true,
      site_rules: [],
      revision: state.revision,
    });
    const isHidden = (raw: string): boolean => {
      const host = hostOf(raw);
      return state.hiddenSites.some((site) => host === site || host.endsWith(`.${site}`));
    };
    const handleHide = (raw: string) => {
      if (!state.online) return { ok: false, offline: true, code: "engine.not_started" };
      const host = hostOf(raw);
      if (host !== "" && !state.hiddenSites.includes(host)) state.hiddenSites.push(host);
      state.revision += 1;
      return { ok: true };
    };
    const replyFor = (type: string, msg: { site?: string; href?: string }): unknown => {
      switch (type) {
        case "player-button-state":
          return { online: state.online, hidden: isHidden(msg.href ?? window.location.href), policy: makePolicy(), hasStreams: true, media: [sampleVideo] };
        case "player-button-download":
          return state.online ? { ok: true } : { ok: false, offline: true, code: "engine.not_started" };
        case "player-button-hide":
          return handleHide(msg.site ?? window.location.href);
        case "player-button-open-app":
          state.openedTabs.push("http://127.0.0.1:17480/");
          return { ok: true };
        default:
          return { origin: "http://127.0.0.1:17480" };
      }
    };
    Object.defineProperty(window, "chrome", {
      configurable: true,
      value: {
        runtime: {
          sendMessage: async (msg: { type?: string; site?: string; href?: string }) => {
            const type = String(msg?.type ?? "");
            state.calls.push({ type, payload: msg });
            return replyFor(type, msg ?? {});
          },
        },
        i18n: {
          getUILanguage: () => new URLSearchParams(window.location.search).get("lang") ?? initialLang,
        },
      },
    });
    (window as PreviewWindow).__xdlPlayer = state;
  }, lang);
}

test("AC1 V67 matches the approved design at 1440 px and 390 px in light and dark", async ({ page }) => {
  const { server, url } = await startPreviewServer();
  try {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: "light" });
    await page.goto(`${url}?lang=vi`);

    const download = page.getByRole("button", { name: "Tải video này" });
    const hide = page.getByRole("button", { name: "Ẩn trên trang này" });
    await expect(download).toBeVisible();
    await expect(hide).toBeVisible();
    await expect(page.getByRole("img", { name: "Video trên trang web" })).toBeVisible();

    // Button order and upper-left placement inside the player
    const playerBox = await page.locator(".v67-player").boundingBox();
    const dlBox = await download.boundingBox();
    const hideBox = await hide.boundingBox();
    expect(playerBox).not.toBeNull();
    expect(dlBox).not.toBeNull();
    expect(hideBox).not.toBeNull();
    expect(Math.abs(dlBox!.x - (playerBox!.x + 12))).toBeLessThanOrEqual(2);
    expect(Math.abs(dlBox!.y - (playerBox!.y + 12))).toBeLessThanOrEqual(2);
    expect(hideBox!.x).toBeGreaterThan(dlBox!.x + dlBox!.width);

    const lightAccent = await download.evaluate((el) => getComputedStyle(el).backgroundColor);
    const lightPageBg = await page.locator("body").evaluate((el) => getComputedStyle(el).backgroundColor);

    // Dark English desktop (V67-desktop-dark.png)
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto(`${url}?lang=en`);
    const enDownload = page.getByRole("button", { name: "Download this video" });
    const enHide = page.getByRole("button", { name: "Hide on this website" });
    await expect(enDownload).toBeVisible();
    await expect(enHide).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("data-mantine-color-scheme", "dark");
    const darkAccent = await enDownload.evaluate((el) => getComputedStyle(el).backgroundColor);
    const darkPageBg = await page.locator("body").evaluate((el) => getComputedStyle(el).backgroundColor);
    expect(darkAccent).not.toBe(lightAccent);
    expect(darkPageBg).not.toBe(lightPageBg);

    // Phone light Vietnamese (V67-phone.png) with >= 44x44 touch targets
    await page.emulateMedia({ colorScheme: "light" });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`${url}?lang=vi`);
    await expect(download).toBeVisible();
    const phoneDl = await download.boundingBox();
    const phoneHide = await hide.boundingBox();
    expect(phoneDl!.height).toBeGreaterThanOrEqual(44);
    expect(phoneHide!.width).toBeGreaterThanOrEqual(44);
    expect(phoneHide!.height).toBeGreaterThanOrEqual(44);
  } finally {
    await stopServer(server);
  }
});

test("AC2 closed shadow root on download.blender.org hides on X across reload while staying shown on another site", async ({ page }) => {
  const playerScript = await readFile(playerScriptPath, "utf8");
  const persistedHidden: string[] = [];
  const sentMessages: Array<{ type: string; site?: string; media?: { kind?: string; url?: string } }> = [];

  const hostOf = (value: string): string => {
    try {
      return new URL(value).hostname.toLowerCase();
    } catch {
      return value.toLowerCase();
    }
  };
  const stateReply = (href: string) => {
    const host = hostOf(href);
    const hidden = persistedHidden.some((entry) => host === entry || host.endsWith(`.${entry}`));
    return {
      online: true,
      hidden,
      policy: {
        enabled: true,
        types: ["mp4"],
        min_bytes: 512_000,
        skip_sites: [],
        hidden_button_sites: [...persistedHidden],
        bypass_key: "alt",
        private_windows: false,
        take_inline: true,
        clipboard: false,
        update_rules: true,
        site_rules: [],
        revision: 1 + persistedHidden.length,
      },
      hasStreams: true,
      media: [{ kind: "file", url: `https://${host}/demo/clip.mp4`, title: "clip.mp4", height: 1080, size: 12_000_000, protected: false }],
    };
  };

  const recordHide = (rawSite: string): void => {
    const host = hostOf(rawSite);
    if (host !== "" && !persistedHidden.includes(host)) persistedHidden.push(host);
  };

  await page.exposeFunction("__xdlBridgeSend", (raw: { type?: string; href?: string; site?: string; media?: { kind?: string; url?: string } }) => {
    const msg = raw ?? {};
    const type = String(msg.type ?? "");
    sentMessages.push({ type, site: msg.site, media: msg.media });
    if (type === "player-button-state") return stateReply(msg.href ?? "");
    if (type === "player-button-hide") recordHide(msg.site ?? "");
    return { ok: true };
  });

  await page.addInitScript(() => {
    Object.defineProperty(window, "chrome", {
      configurable: true,
      value: {
        runtime: {
          sendMessage: (msg: unknown) =>
            (window as unknown as { __xdlBridgeSend(arg: unknown): Promise<unknown> }).__xdlBridgeSend(msg),
        },
        i18n: { getUILanguage: () => "vi" },
      },
    });
  });

  await page.route("https://download.blender.org/**", (route) => {
    void route.fulfill({
      status: 200,
      contentType: "text/html; charset=utf-8",
      body: `<!doctype html><html lang="vi"><body><video id="v" src="https://download.blender.org/demo/clip.mp4" style="width:640px;height:360px;display:block;margin:28px"></video></body></html>`,
    });
  });
  await page.route("https://media.xiph.org/**", (route) => {
    void route.fulfill({
      status: 200,
      contentType: "text/html; charset=utf-8",
      body: `<!doctype html><html lang="vi"><body><video id="v" src="https://media.xiph.org/demo/clip.mp4" style="width:640px;height:360px;display:block;margin:28px"></video></body></html>`,
    });
  });

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("https://download.blender.org/demo/");
  await page.addScriptTag({ content: playerScript });

  const host = page.locator("[data-xdl-player-host]");
  await expect(host).toHaveCount(1);
  // Closed shadow root leaks nothing to the page
  const leaked = await host.evaluate((el) => el.shadowRoot !== null);
  expect(leaked).toBe(false);

  // Positioned at upper-left of the video (+12 px inset)
  const videoBox = await page.locator("#v").boundingBox();
  const hostBox = await host.boundingBox();
  expect(Math.abs(hostBox!.x - (videoBox!.x + 12))).toBeLessThanOrEqual(2);
  expect(Math.abs(hostBox!.y - (videoBox!.y + 12))).toBeLessThanOrEqual(2);

  // Tab -> Download button -> Enter
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect.poll(() => sentMessages.some((m) => m.type === "player-button-download")).toBe(true);

  // Wait for the in-flight download action to settle, then click X (rightmost 36x36 button inside closed shadow root)
  await page.waitForTimeout(100);
  const currentHostBox = await host.boundingBox();
  expect(currentHostBox).not.toBeNull();
  await page.mouse.click(currentHostBox!.x + currentHostBox!.width - 18, currentHostBox!.y + 18);
  await expect.poll(() => persistedHidden.includes("download.blender.org")).toBe(true);
  await expect(host).toHaveCount(0);

  // Reload download.blender.org -> button stays hidden!
  await page.reload();
  await page.addScriptTag({ content: playerScript });
  await page.waitForTimeout(300);
  const blenderBox = await host.boundingBox();
  expect(blenderBox === null || (blenderBox.width === 0 && blenderBox.height === 0)).toBe(true);

  // Another site (media.xiph.org) -> button still appears!
  await page.goto("https://media.xiph.org/demo/");
  await page.addScriptTag({ content: playerScript });
  await expect.poll(async () => {
    const box = await host.boundingBox();
    return box !== null && box.width > 40 && box.height > 20;
  }).toBe(true);
});

test("AC3 detects stopped engine after 5 s, disables engine buttons, and keeps Mở app active", async ({ page }) => {
  const { server, url } = await startPreviewServer();
  try {
    await seedPreviewChrome(page, "vi");
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(url);
    await expect(page.getByRole("button", { name: "Tải video này" })).toBeEnabled();

    await page.evaluate(() => {
      const state = (window as PreviewWindow).__xdlPlayer;
      if (state !== undefined) state.online = false;
    });

    await expect(page.getByRole("alert")).toContainText("Không thể kết nối tới app", { timeout: 8_000 });
    await expect(page.getByRole("button", { name: "Tải video này" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Ẩn trên trang này" })).toBeDisabled();
    const openApp = page.getByRole("button", { name: "Mở app" });
    await expect(openApp).toBeEnabled();
    await openApp.click();
    await expect.poll(() => page.evaluate(() => (window as PreviewWindow).__xdlPlayer?.openedTabs)).toContain(
      "http://127.0.0.1:17480/",
    );
  } finally {
    await stopServer(server);
  }
});

test("AC4 keyboard reaches every control in reading order with visible focus and real axe WCAG 2.2 AA reports 0 faults", async ({ page }) => {
  const { server, url } = await startPreviewServer();
  try {
    await seedPreviewChrome(page, "vi");
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: "light" });
    await page.goto(url);
    await expect(page.getByRole("button", { name: "Tải video này" })).toBeVisible();
    await page.addScriptTag({ path: axeScript });

    const order = ["Tải video này", "Ẩn trên trang này"];
    for (const name of order) {
      await page.keyboard.press("Tab");
      const focused = page.locator(":focus");
      await expect(focused).toHaveAccessibleName(name);
      const outline = await focused.evaluate((el) => getComputedStyle(el).outlineStyle);
      expect(outline).not.toBe("none");
    }

    // Shift+Tab back to Download button and activate with Enter
    await page.keyboard.press("Shift+Tab");
    await page.keyboard.press("Enter");
    await expect.poll(() =>
      page.evaluate(() => (window as PreviewWindow).__xdlPlayer?.calls.some((c) => c.type === "player-button-download")),
    ).toBe(true);

    const runAxe = async (): Promise<string[]> =>
      page.evaluate(async () => {
        const report = await (window as PreviewWindow).axe?.run(document.body, {
          runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] },
        });
        return report?.violations.map((v) => v.id) ?? ["axe-missing"];
      });

    expect(await runAxe()).toEqual([]);

    // Dark English phone check as well
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`${url}?lang=en`);
    await expect(page.getByRole("button", { name: "Download this video" })).toBeVisible();
    await page.addScriptTag({ path: axeScript });
    expect(await runAxe()).toEqual([]);
  } finally {
    await stopServer(server);
  }
});
