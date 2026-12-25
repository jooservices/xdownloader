import { call } from "../bridge/port.ts";
import { createBrowser, listenForDownloads } from "../browsers/index.ts";
import { offerDownload } from "../capture/offer.ts";

declare const __BROWSER__: "chrome" | "edge" | "firefox";

const extension = createBrowser(__BROWSER__, chrome);
const tools = {
  call,
  pause: (id: number) => extension.downloads.pause(id),
  resume: (id: number) => extension.downloads.resume(id),
};
let capturedCount = 0;
listenForDownloads(extension, (item) => {
  capturedCount += 1;
  // The count is stored before the offer starts, so the offer cannot disturb it.
  void chrome.storage.local.set({ lastDownloadId: item.id, capturedCount }).then(() => offerDownload(tools, item));
});
