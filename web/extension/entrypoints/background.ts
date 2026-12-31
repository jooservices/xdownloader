import { createBrowser, listenForDownloads } from "../browsers/index.ts";
import { createBridge, type HostPort } from "../bridge/port.ts";
import { handle, resumePending } from "../capture/handoff.ts";
import { installCaught, type SessionArea } from "../capture/live.ts";

declare const __BROWSER__: "chrome" | "edge" | "firefox";

const extension = createBrowser(__BROWSER__, chrome);
const bridge = createBridge(() => extension.connectHost() as unknown as HostPort);
let capturedCount = 0;

const caught = installCaught({
  call: (method, path, body, headers) => bridge.call(method, path, body, headers),
  session: readSession,
  download: (link) => chrome.downloads.download({ url: link }),
  open: (url) => {
    void chrome.tabs.create({ url });
  },
  activeTab: () => chrome.tabs.query({ active: true, currentWindow: true }),
  onConnect: chrome.runtime.onConnect,
  now: () => Date.now(),
  wait: (ms) =>
    new Promise((resolve) => {
      setTimeout(resolve, ms);
    }),
});

function readSession(): SessionArea | undefined {
  const area = globalThis.chrome?.storage?.session;
  if (area === undefined) return undefined;
  return {
    get: (keys) => area.get(keys),
    set: (items) => area.set(items),
  };
}

void resumePending(extension).then((states) => {
  const confirmed: number[] = [];
  for (const [id, state] of states) {
    if (state === "confirmed") confirmed.push(id);
  }
  void caught.afterResume(confirmed);
});

listenForDownloads(extension, (item) => {
  void caught.accept(item, async () => {
    capturedCount += 1;
    // The count is stored before the handoff starts, so the handoff cannot disturb it.
    await chrome.storage.local.set({ lastDownloadId: item.id, capturedCount });
    return handle(item, extension, () => caught.cookieHelp(item));
  });
});
