import { createBrowser, listenForDownloads } from "../browsers/index.ts";
import { createBridge, type HostPort } from "../bridge/port.ts";
import { handle, resumePending } from "../capture/handoff.ts";
import { watchOnce } from "../capture/finished.ts";
import { contextFor } from "../capture/context.ts";
import { watchForms, type FormSessionArea, type FormTools } from "../capture/form.ts";
import { inlineOfferKey, watchInline, type InlineOffer, type InlineTools } from "../capture/inline.ts";
import { isOwnCancel, recordCancel, watchUserCancels, type CancelArea } from "../capture/cancels.ts";
import { createPolicyStore, type PolicyStorageArea } from "../capture/policy.ts";
import { installCaught, type SessionArea } from "../capture/live.ts";
import { VERIFY_COMMAND, heldDownloadOf, needsCheck, reportMiss, verify, type ChallengeTools, type Held } from "../capture/challenge.ts";
import { headersFor } from "../capture/context.ts";
import { captureKey } from "../capture/key.ts";
import { answerEngineOrigin } from "../capture/relay.ts";
import { NOTICE_COMMAND, menus, registerMenus, runMenu, type MenuTools } from "../capture/menus.ts";
import { answerRescan, type RescanTools } from "../capture/rescan.ts";
import { QUIET_MS, SCROLL_LIMIT, pageHtml, scrollToEnd } from "../capture/scroll.ts";
import { answerPlayerMessage, type PlayerHostTools } from "../media/player.ts";
import { createTabMedia, watchTabResponses } from "../media/tabs.ts";

declare const __BROWSER__: "chrome" | "edge" | "firefox";

const extension = createBrowser(__BROWSER__, chrome);
const bridge = createBridge(() => extension.connectHost() as unknown as HostPort);
let capturedCount = 0;

function readLocal(): PolicyStorageArea | undefined {
  const area = globalThis.chrome?.storage?.local;
  if (area === undefined) return undefined;
  return {
    get: (keys) => area.get(keys),
    set: (items) => area.set(items),
  };
}

const policyStore = createPolicyStore({
  call: (method, path, body) => bridge.call(method, path, body),
  listen: (kinds, onEvent) => bridge.listen(kinds, onEvent),
  local: readLocal,
  session: readSession,
});

void policyStore.sync();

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
  onBypass: (keys) => policyStore.noteModifier(keys),
  onBrowserChosen: (link) => void recordCancel(readLocal(), link, Date.now()),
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
    return handle(item, extension, () => caught.cookieHelp(item), policyStore);
  });
});

watchOnce(extension, (item) => {
  void handle(item, extension, undefined, policyStore);
});

watchUserCancels({
  downloads: chrome.downloads,
  area: (): CancelArea | undefined => readLocal(),
  ours: isOwnCancel,
  now: () => Date.now(),
});

const inlineTools: InlineTools = {
  browser: __BROWSER__,
  permissions: chrome.permissions,
  webRequest: () => globalThis.chrome?.webRequest as unknown as ReturnType<InlineTools["webRequest"]>,
  policy: () => policyStore.current(),
  reportMiss: (miss) => policyStore.reportMiss(miss),
  keyHeld: (key) => policyStore.isKeyHeld(key),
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
  policy: () => policyStore.current(),
  reportMiss: (miss) => policyStore.reportMiss(miss),
  recordEngineOff: (miss) => policyStore.recordEngineOff(miss),
  keyHeld: (key) => policyStore.isKeyHeld(key),
};

const tabMedia = createTabMedia();
let watchingTabMedia = false;

async function startTabMediaWatch(): Promise<void> {
  if (watchingTabMedia) return;
  const webRequest = globalThis.chrome?.webRequest;
  if (webRequest === undefined) return;
  const granted = await chrome.permissions.contains({ permissions: ["webRequest"], origins: ["<all_urls>"] }).catch(() => false);
  if (!granted || watchingTabMedia) return;
  watchingTabMedia = true;
  watchTabResponses(webRequest as unknown as Parameters<typeof watchTabResponses>[0], tabMedia);
}

chrome.tabs.onRemoved.addListener((tabId) => {
  tabMedia.clear(tabId);
});

chrome.tabs.onUpdated.addListener((tabId, changeInfo) => {
  if (changeInfo.url !== undefined) tabMedia.clear(tabId);
});

chrome.permissions.onAdded.addListener((added) => {
  const webRequestAdded = added.permissions?.includes("webRequest") || added.permissions?.includes("webRequestBlocking");
  const hostAdded = added.origins?.some((origin) => origin === "<all_urls>" || origin.startsWith("http://") || origin.startsWith("https://"));
  if (webRequestAdded || hostAdded) {
    void watchInline(inlineTools).catch(() => undefined);
    void watchForms(formTools).catch(() => undefined);
    void startTabMediaWatch().catch(() => undefined);
  }
});

void watchInline(inlineTools).catch(() => undefined);
void watchForms(formTools).catch(() => undefined);
void startTabMediaWatch().catch(() => undefined);

const PAGE_MARKERS = ["challenges.cloudflare.com", "hcaptcha.com", "google.com/recaptcha"];

const challengeTools: ChallengeTools = {
  call: (method, path, body) => bridge.call(method, path, body),
  openTab: async (url) => (await chrome.tabs.create({ url })).id ?? null,
  stillChecks: async (tabId) => {
    const [found] = await chrome.scripting.executeScript({
      target: { tabId },
      func: (markers: string[]) => {
        const html = document.documentElement.outerHTML.toLowerCase();
        return markers.some((marker) => html.includes(marker));
      },
      args: [PAGE_MARKERS],
    });
    return found?.result === true;
  },
  headersFor: (url) => headersFor({ url, finalUrl: url, referrer: "", incognito: false }),
  onLoaded: (listener) => {
    const on = (tabId: number, change: { status?: string }): void => {
      if (change.status === "complete") listener(tabId);
    };
    chrome.tabs.onUpdated.addListener(on);
    return () => chrome.tabs.onUpdated.removeListener(on);
  },
  onClosed: (listener) => {
    chrome.tabs.onRemoved.addListener(listener);
    return () => chrome.tabs.onRemoved.removeListener(listener);
  },
};

async function heldDownload(id: string): Promise<Held | null> {
  const found = await bridge.call<Held>("GET", `/downloads/${encodeURIComponent(id)}`).catch(() => null);
  return found !== null && needsCheck(found) ? found : null;
}

// The engine holds a download for a human check: list it as a miss, then wait for the press.
bridge.listen([], (event) => {
  const id = heldDownloadOf(event);
  if (id === null) return;
  void heldDownload(id).then((held) => (held === null ? undefined : reportMiss(held, challengeTools.call)));
});

// "Mở để xác minh" asks for the page of a held download to be opened.
const rescanTools: RescanTools = {
  tabs: () => chrome.tabs.query({}),
  scroll: async (tabId) => {
    const target = { tabId };
    const [scrolled] = await chrome.scripting.executeScript({ target, func: scrollToEnd, args: [SCROLL_LIMIT, QUIET_MS] });
    const [page] = await chrome.scripting.executeScript({ target, func: pageHtml });
    if (typeof page?.result !== "string") return undefined;
    return { html: page.result, stopped: scrolled?.result === "limit" ? "limit" : "end" };
  },
  call: (method, path, body) => bridge.call(method, path, body),
};

const playerTools: PlayerHostTools = {
  call: (method, path, body, headers) => bridge.call(method, path, body, headers),
  policy: () => policyStore.current(),
  applyPolicy: (next) => policyStore.apply(next),
  tabMedia: (tabId) => tabMedia.list(tabId),
  headersFor,
  captureKey,
  engineOrigin: () => bridge.engineOrigin(),
  openTab: (url) => chrome.tabs.create({ url }),
};

chrome.runtime.onMessage.addListener((message: unknown, sender, respond) => {
  if (answerEngineOrigin(message, () => bridge.engineOrigin(), respond)) return;
  if (tabMedia.answerMessage(message, sender.tab?.id, respond)) return;
  if (answerPlayerMessage(message, sender, playerTools, respond)) return true;
  // The answer of a rescan comes later, so the channel stays open.
  if (answerRescan(message, sender.url, bridge.engineOrigin(), rescanTools, respond)) return true;
  const row = message as { type?: unknown; downloadId?: unknown };
  if (row.type !== VERIFY_COMMAND || typeof row.downloadId !== "string") return;
  void heldDownload(row.downloadId).then((held) => (held === null ? undefined : verify(held, challengeTools)));
});

// The context menu: one entry each for a link, an image, a selection, the page, all images on the page and all tabs.
const menuTools: MenuTools = {
  has: (permission) => chrome.permissions.contains({ permissions: [permission] }),
  request: (permission) => chrome.permissions.request({ permissions: [permission] }),
  create: (entry) => {
    chrome.contextMenus.create(entry as chrome.contextMenus.CreateProperties);
  },
  tabs: () => chrome.tabs.query({}),
  askPage: (tabId, query) => chrome.tabs.sendMessage(tabId, query),
  tell: async (tabId, text) => {
    await chrome.tabs.sendMessage(tabId, { type: NOTICE_COMMAND, text });
  },
  call: (method, path, body) => bridge.call(method, path, body),
  headers: headersFor,
  open: (url) => {
    void chrome.tabs.create({ url });
  },
  engineOrigin: () => bridge.engineOrigin(),
  log: (code) => {
    console.warn(code);
  },
};

// The worker starts many times; the entries are made again each time, so none is doubled.
void chrome.contextMenus.removeAll().then(() => registerMenus(menuTools));

chrome.contextMenus.onClicked.addListener((info, tab) => {
  const kind = menus.find((name) => name === info.menuItemId);
  if (kind !== undefined) void runMenu(kind, info, tab ?? {}, menuTools);
});
