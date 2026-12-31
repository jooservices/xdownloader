import { createBrowser, listenForDownloads } from "../browsers/index.ts";
import { createBridge, type HostPort } from "../bridge/port.ts";
import { handle, resumePending } from "../capture/handoff.ts";
import { watchOnce } from "../capture/finished.ts";
import { contextFor } from "../capture/context.ts";
import { watchForms, type FormSessionArea, type FormTools } from "../capture/form.ts";
import { inlineOfferKey, watchInline, type CapturePolicy, type InlineOffer, type InlineTools } from "../capture/inline.ts";
import { installCaught, type SessionArea } from "../capture/live.ts";

declare const __BROWSER__: "chrome" | "edge" | "firefox";

const extension = createBrowser(__BROWSER__, chrome);
const bridge = createBridge(() => extension.connectHost() as unknown as HostPort);
let capturedCount = 0;

const caught = installCaught({
  call: (method, path, body, headers) => bridge.call(method, path, body, headers),
  engineOrigin: () => bridge.engineOrigin(),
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

watchOnce(extension, (item) => {
  void handle(item, extension);
});

const inlineTools: InlineTools = {
  browser: __BROWSER__,
  permissions: chrome.permissions,
  webRequest: () => globalThis.chrome?.webRequest as unknown as ReturnType<InlineTools["webRequest"]>,
  policy: () => bridge.call<CapturePolicy>("GET", "/capture-policy"),
  download: (url) => chrome.downloads.download({ url }),
  offer: async (offer: InlineOffer) => {
    const session = chrome.storage.session;
    if (session === undefined) return;
    await session.set({ [inlineOfferKey(offer.tabId)]: offer });
    await chrome.action.setBadgeText({ tabId: offer.tabId, text: "APP" });
    await chrome.action.setTitle({ tabId: offer.tabId, title: "Tải bằng app" });
  },
  clearOffer: async (tabId: number) => {
    const session = chrome.storage.session;
    if (session === undefined) return;
    await session.remove(inlineOfferKey(tabId));
    await chrome.action.setBadgeText({ tabId, text: "" });
    await chrome.action.setTitle({ tabId, title: "xDownloader" });
  },
};

const formTools: FormTools = {
  browser: __BROWSER__,
  permissions: chrome.permissions,
  webRequest: () => globalThis.chrome?.webRequest as unknown as ReturnType<FormTools["webRequest"]>,
  ...(__BROWSER__ === "firefox" ? {} : { downloads: chrome.downloads }),
  session: (): FormSessionArea | undefined => {
    const area = globalThis.chrome?.storage?.session;
    if (area === undefined) return undefined;
    return { get: (keys) => area.get(keys), set: (items) => area.set(items), remove: (keys) => area.remove(keys) };
  },
  context: contextFor,
  call: (method, path, body, headers) => bridge.call(method, path, body, headers),
};

chrome.permissions.onAdded.addListener((added) => {
  const webRequestAdded = added.permissions?.includes("webRequest") || added.permissions?.includes("webRequestBlocking");
  const hostAdded = added.origins?.some((origin) => origin === "<all_urls>" || origin.startsWith("http://") || origin.startsWith("https://"));
  if (webRequestAdded || hostAdded) {
    void watchInline(inlineTools).catch(() => undefined);
    void watchForms(formTools).catch(() => undefined);
  }
});

void watchInline(inlineTools).catch(() => undefined);
void watchForms(formTools).catch(() => undefined);
