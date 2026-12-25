import { createBrowser, listenForDownloads } from "../browsers/index.ts";
import { handle, resumePending } from "../capture/handoff.ts";

declare const __BROWSER__: "chrome" | "edge" | "firefox";

const extension = createBrowser(__BROWSER__, chrome);
let capturedCount = 0;
void resumePending(extension);
listenForDownloads(extension, (item) => {
  capturedCount += 1;
  // The count is stored before the handoff starts, so the handoff cannot disturb it.
  void chrome.storage.local.set({ lastDownloadId: item.id, capturedCount }).then(() => handle(item, extension));
});
