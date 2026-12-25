import { describe, expect, it, vi } from "vitest";
import { createBrowser, listenForDownloads, proxyAvailable, type BrowserName } from "./index.ts";

const names: BrowserName[] = ["chrome", "edge", "firefox"];

function api() {
  let created: ((item: { id: number; url: string; filename: string }) => void) | undefined;
  const downloads = {
    onCreated: {
      addListener: vi.fn((listener: typeof created) => {
        created = listener;
      }),
    },
  };
  const menus = {};
  const port = { name: "host" };
  const runtime = { connectNative: vi.fn(() => port) };
  return {
    extension: { downloads, contextMenus: menus, runtime },
    created: (item: { id: number; url: string; filename: string }) => created?.(item),
    port,
  };
}

describe("AC1 one browser interface", () => {
  it.each(names)("creates the shared interface for %s", (name) => {
    const fixture = api();
    const browser = createBrowser(name, fixture.extension);
    expect(browser.name).toBe(name);
    expect(browser.canStopRequests).toBe(name === "firefox");
    expect(browser.downloads).toBe(fixture.extension.downloads);
    expect(browser.menus).toBe(fixture.extension.contextMenus);
    expect(browser.connectHost()).toBe(fixture.port);
    expect(fixture.extension.runtime.connectNative).toHaveBeenCalledWith("com.jooservices.xdownloader");
  });

  it.each(names)("sees a ZIP download once for %s", (name) => {
    const fixture = api();
    const browser = createBrowser(name, fixture.extension);
    const seen = vi.fn();
    listenForDownloads(browser, seen);
    const item = { id: 7, url: "https://example.test/file.zip", filename: "file.zip" };
    fixture.created(item);
    fixture.created(item);
    expect(seen).toHaveBeenCalledTimes(1);
    expect(seen).toHaveBeenCalledWith(item);
  });
});

describe("AC2 optional proxy API", () => {
  it("reports proxy unavailable when the browser object has no proxy API", () => {
    expect(proxyAvailable({})).toBe(false);
  });

  it("reports proxy available when the browser object has the proxy API", () => {
    expect(proxyAvailable({ proxy: {} })).toBe(true);
  });
});
