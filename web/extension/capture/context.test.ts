import { afterEach, describe, expect, it, vi } from "vitest";
import { headersFor } from "./context.ts";

afterEach(() => {
  vi.unstubAllGlobals();
});

function browser(options: {
  allowed?: boolean;
  originAccess?: boolean;
  cookies?: { name: string; value: string }[];
  permissionError?: boolean;
  cookieError?: boolean;
  userAgent?: string;
  language?: string;
  languages?: string[];
} = {}) {
  const contains = vi.fn(async () => {
    if (options.permissionError) throw new Error("permission lookup failed");
    return (options.allowed ?? false) && (options.originAccess ?? true);
  });
  const getAll = vi.fn(async () => {
    if (options.cookieError) throw new Error("cookie lookup failed");
    return options.cookies ?? [];
  });
  vi.stubGlobal("chrome", {
    permissions: { contains },
    cookies: { getAll },
  });
  vi.stubGlobal("navigator", {
    userAgent: options.userAgent ?? "Browser/1",
    language: options.language ?? "en-US",
    languages: options.languages ?? ["en-US", "en"],
  });
  return { contains, getAll };
}

describe("headersFor", () => {
  it("reads cookies only for the final download URL when cookie permission is present", async () => {
    const api = browser({ allowed: true, cookies: [{ name: "sid", value: "secret" }, { name: "theme", value: "dark" }] });
    await expect(
      headersFor({ id: 1, url: "https://site.test/start", finalUrl: "https://cdn.test/file", referrer: "https://site.test/page" } as chrome.downloads.DownloadItem),
    ).resolves.toEqual([
      { name: "Cookie", value: "sid=secret; theme=dark" },
      { name: "Referer", value: "https://site.test/page" },
      { name: "User-Agent", value: "Browser/1" },
      { name: "Accept-Language", value: "en-US,en" },
    ]);
    expect(api.contains).toHaveBeenCalledWith({ permissions: ["cookies"], origins: ["https://cdn.test/*"] });
    expect(api.getAll).toHaveBeenCalledWith({ url: "https://cdn.test/file" });
  });

  it("does not read cookies without permission and keeps the browser context headers", async () => {
    const api = browser();
    await expect(
      headersFor({ id: 2, url: "https://site.test/file", referrer: "https://site.test/page" } as chrome.downloads.DownloadItem),
    ).resolves.toEqual([
      { name: "Referer", value: "https://site.test/page" },
      { name: "User-Agent", value: "Browser/1" },
      { name: "Accept-Language", value: "en-US,en" },
    ]);
    expect(api.getAll).not.toHaveBeenCalled();
  });

  it("does not read cookies when the Cookie permission exists without access to the site", async () => {
    const api = browser({ allowed: true, originAccess: false, cookies: [{ name: "sid", value: "private" }] });
    await expect(
      headersFor({ id: 10, url: "https://site.test/file", referrer: "https://site.test/page" } as chrome.downloads.DownloadItem),
    ).resolves.toEqual([
      { name: "Referer", value: "https://site.test/page" },
      { name: "User-Agent", value: "Browser/1" },
      { name: "Accept-Language", value: "en-US,en" },
    ]);
    expect(api.contains).toHaveBeenCalledWith({ permissions: ["cookies"], origins: ["https://site.test/*"] });
    expect(api.getAll).not.toHaveBeenCalled();
  });

  it("does not read the regular profile cookie store for an incognito download", async () => {
    const api = browser({ allowed: true, cookies: [{ name: "sid", value: "private" }] });
    await expect(
      headersFor({ id: 11, url: "https://site.test/file", incognito: true } as chrome.downloads.DownloadItem),
    ).resolves.toEqual([
      { name: "User-Agent", value: "Browser/1" },
      { name: "Accept-Language", value: "en-US,en" },
    ]);
    expect(api.getAll).not.toHaveBeenCalled();
  });

  it("returns available headers when permission or cookie lookup fails", async () => {
    const permission = browser({ permissionError: true });
    await expect(headersFor({ id: 3, url: "https://site.test/file" } as chrome.downloads.DownloadItem)).resolves.toEqual([
      { name: "User-Agent", value: "Browser/1" },
      { name: "Accept-Language", value: "en-US,en" },
    ]);
    expect(permission.getAll).not.toHaveBeenCalled();

    const cookie = browser({ allowed: true, cookieError: true });
    await expect(headersFor({ id: 4, url: "https://site.test/file" } as chrome.downloads.DownloadItem)).resolves.toEqual([
      { name: "User-Agent", value: "Browser/1" },
      { name: "Accept-Language", value: "en-US,en" },
    ]);
    expect(cookie.getAll).toHaveBeenCalledTimes(1);
  });

  it("uses the original URL when finalUrl is empty and omits empty cookie and browser values", async () => {
    const api = browser({ allowed: true, cookies: [], userAgent: "", language: "fr", languages: [] });
    await expect(
      headersFor({ id: 6, url: "https://site.test/file", finalUrl: "" } as chrome.downloads.DownloadItem),
    ).resolves.toEqual([{ name: "Accept-Language", value: "fr" }]);
    expect(api.getAll).toHaveBeenCalledWith({ url: "https://site.test/file" });
  });

  it("uses the single browser language when a language list is unavailable", async () => {
    vi.stubGlobal("chrome", undefined);
    vi.stubGlobal("navigator", { userAgent: "Browser/2", language: "de-DE" });
    await expect(headersFor({ id: 7, url: "ftp://site.test/file" } as chrome.downloads.DownloadItem)).resolves.toEqual([
      { name: "User-Agent", value: "Browser/2" },
      { name: "Accept-Language", value: "de-DE" },
    ]);
  });

  it("omits empty and non-web context values and handles missing extension APIs", async () => {
    vi.stubGlobal("chrome", undefined);
    vi.stubGlobal("navigator", { userAgent: "", language: "", languages: [] });
    await expect(headersFor({ id: 5, url: "file:///C:/file" } as chrome.downloads.DownloadItem)).resolves.toEqual([]);
    await expect(headersFor({ id: 8, url: "not a URL" } as chrome.downloads.DownloadItem)).resolves.toEqual([]);
    vi.stubGlobal("navigator", undefined);
    await expect(headersFor({ id: 9, url: "https://site.test/file" } as chrome.downloads.DownloadItem)).resolves.toEqual([]);
  });
});
