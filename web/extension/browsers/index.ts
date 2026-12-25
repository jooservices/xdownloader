export type BrowserName = "chrome" | "edge" | "firefox";

export interface Browser {
  name: BrowserName;
  canStopRequests: boolean;
  downloads: typeof chrome.downloads;
  menus: typeof chrome.contextMenus;
  connectHost(): chrome.runtime.Port;
}

type BrowserApi = Pick<typeof chrome, "downloads" | "contextMenus"> & {
  runtime: Pick<typeof chrome.runtime, "connectNative">;
};

type DownloadItem = Parameters<Parameters<typeof chrome.downloads.onCreated.addListener>[0]>[0];

export const HOST_NAME = "com.jooservices.xdownloader";

export function createBrowser(name: BrowserName, api: BrowserApi): Browser {
  return {
    name,
    canStopRequests: name === "firefox",
    downloads: api.downloads,
    menus: api.contextMenus,
    connectHost: () => api.runtime.connectNative(HOST_NAME),
  };
}

export function listenForDownloads(browser: Browser, onDownload: (item: DownloadItem) => void): void {
  const seen = new Set<number>();
  browser.downloads.onCreated.addListener((item) => {
    if (seen.has(item.id)) return;
    seen.add(item.id);
    onDownload(item);
  });
}

export function proxyAvailable(api: { proxy?: unknown }): boolean {
  return api.proxy !== undefined;
}
