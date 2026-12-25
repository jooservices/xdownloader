import { browser as webExtension } from "wxt/browser";
import { defineBackground } from "wxt/utils/define-background";
import { createBrowser, listenForDownloads } from "../browsers/index.ts";

export default defineBackground(() => {
  const browserApi = webExtension as typeof chrome;
  const name = import.meta.env.BROWSER === "firefox" ? "firefox" : import.meta.env.BROWSER === "edge" ? "edge" : "chrome";
  const extension = createBrowser(name, browserApi);
  let capturedCount = 0;
  listenForDownloads(extension, (item) => {
    capturedCount += 1;
    void browserApi.storage.local.set({ lastDownloadId: item.id, capturedCount });
  });
});
