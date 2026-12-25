import { createBrowser, listenForDownloads } from "../browsers/index.ts";

declare const __BROWSER__: "chrome" | "edge" | "firefox";

const extension = createBrowser(__BROWSER__, chrome);
let capturedCount = 0;
listenForDownloads(extension, (item) => {
  capturedCount += 1;
  void chrome.storage.local.set({ lastDownloadId: item.id, capturedCount });
});
