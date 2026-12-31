import { BridgeError, createBridge, type Bridge, type HostPort } from "../bridge/port.ts";
import type { Browser } from "../browsers/index.ts";
import { offerDownload, type Capture } from "./offer.ts";
import { contextFor } from "./context.ts";
import { fileWhenDone } from "./finished.ts";
import { knownOnce, linkOf, route } from "./kinds.ts";

export type State = "seen" | "offered" | "confirmed" | "returned";
export type Signal = "accepted" | "receiving" | "refused" | "timeout" | "browser_done";

export interface HandoffEntry {
  id: number;
  captureId: string | null;
  state: State;
  deadline: number;
}

type OfferedEntry = HandoffEntry & { captureId: string };

export const POLL_INTERVAL_MS = 300;
export const DATA_LIMIT_MS = 10_000;
export const START_LIMIT_MS = 20_000;

const STORAGE_PREFIX = "handoff:";
const RETURN_SIGNALS = new Set<Signal>(["refused", "timeout", "browser_done"]);
const bridges = new WeakMap<Browser, Bridge>();

/** Pure transition table for download handoff. `confirmed` and `returned` are final. */
export function next(state: State, signal: Signal): State {
  if (state === "confirmed" || state === "returned") return state;
  if (RETURN_SIGNALS.has(signal)) return "returned";
  if (state === "seen" && signal === "accepted") return "offered";
  if (state === "offered" && signal === "receiving") return "confirmed";
  return state;
}

function bridgeOf(browser: Browser): Bridge {
  const existing = bridges.get(browser);
  if (existing !== undefined) return existing;
  const created = createBridge(() => browser.connectHost() as unknown as HostPort);
  bridges.set(browser, created);
  return created;
}

function sessionArea(): chrome.storage.SessionStorageArea | undefined {
  return globalThis.chrome?.storage?.session;
}

async function saveEntry(entry: HandoffEntry): Promise<void> {
  const store = sessionArea();
  if (store === undefined) return;
  await store.set({ [`${STORAGE_PREFIX}${String(entry.id)}`]: entry }).catch(() => undefined);
}

async function cancelBrowser(downloads: Browser["downloads"], id: number): Promise<void> {
  await downloads.cancel(id).catch(() => undefined);
  await downloads.removeFile(id).catch(() => undefined);
  await downloads.erase({ id }).catch(() => undefined);
}

async function resumeBrowser(downloads: Browser["downloads"], id: number): Promise<void> {
  await downloads.resume(id).catch(() => undefined);
}

async function finish(entry: HandoffEntry, signal: Signal, browser: Browser): Promise<State> {
  const finalState = next(entry.state, signal);
  if (finalState === "confirmed") await cancelBrowser(browser.downloads, entry.id);
  else await resumeBrowser(browser.downloads, entry.id);
  await saveEntry({ ...entry, state: finalState });
  return finalState;
}

async function dropCapture(captureId: string, bridge: Bridge): Promise<boolean> {
  try {
    await bridge.call("DELETE", `/captures/${encodeURIComponent(captureId)}`);
    return false;
  } catch (error) {
    return error instanceof BridgeError && error.code === "capture.confirmed";
  }
}

async function abandonCapture(
  entry: OfferedEntry,
  browser: Browser,
  bridge: Bridge,
  fallback: "timeout" | "browser_done",
): Promise<State> {
  const confirmed = await dropCapture(entry.captureId, bridge);
  return finish(entry, confirmed ? "receiving" : fallback, browser);
}

async function isBrowserComplete(downloads: Browser["downloads"], id: number): Promise<boolean> {
  const found = await downloads.search({ id }).catch(() => []);
  return found[0]?.state === "complete";
}

interface BrowserWatcher {
  isDone(): boolean;
  wait(ms: number): Promise<void>;
  stop(): void;
}

function watchBrowserDone(downloads: Browser["downloads"], id: number): BrowserWatcher {
  let done = false;
  let wake: (() => void) | undefined;
  const onChanged = (delta: chrome.downloads.DownloadDelta): void => {
    if (delta.id === id && delta.state?.current === "complete") {
      done = true;
      wake?.();
    }
  };
  downloads.onChanged.addListener(onChanged);
  return {
    isDone: () => done,
    wait: (ms: number) =>
      new Promise<void>((resolve) => {
        const settle = (): void => {
          clearTimeout(timer);
          wake = undefined;
          resolve();
        };
        const timer = setTimeout(settle, ms);
        wake = settle;
      }),
    stop: () => downloads.onChanged.removeListener(onChanged),
  };
}

async function pollStep(
  entry: OfferedEntry,
  browser: Browser,
  bridge: Bridge,
  cookiePermission: boolean,
  onCookieHelp?: () => void | Promise<void>,
): Promise<State | null> {
  try {
    const capture = await bridge.call<Capture>("GET", `/captures/${encodeURIComponent(entry.captureId)}`);
    if (capture.state === "receiving") return finish(entry, "receiving", browser);
    if (capture.state === "refused") {
      await tellCookieHelp(cookiePermission, onCookieHelp);
      return finish(entry, "refused", browser);
    }
    return null;
  } catch {
    return abandonCapture(entry, browser, bridge, "timeout");
  }
}

async function pollCapture(
  entry: OfferedEntry,
  browser: Browser,
  bridge: Bridge,
  immediate: boolean,
  cookiePermission = true,
  onCookieHelp?: () => void | Promise<void>,
): Promise<State> {
  if (await isBrowserComplete(browser.downloads, entry.id)) {
    return abandonCapture(entry, browser, bridge, "browser_done");
  }
  const watcher = watchBrowserDone(browser.downloads, entry.id);
  try {
    let checkNow = immediate;
    while (true) {
      if (watcher.isDone()) return abandonCapture(entry, browser, bridge, "browser_done");
      const remaining = entry.deadline - Date.now();
      if (remaining <= 0) return abandonCapture(entry, browser, bridge, "timeout");
      if (checkNow) {
        const decided = await pollStep(entry, browser, bridge, cookiePermission, onCookieHelp);
        if (decided !== null) return decided;
      } else {
        await watcher.wait(Math.min(POLL_INTERVAL_MS, remaining));
      }
      checkNow = !checkNow;
    }
  } finally {
    watcher.stop();
  }
}

/**
 * Catches one browser download and cancels the browser's copy only after the engine reports
 * `receiving`; on every other outcome the browser keeps and finishes the download.
 */
async function tellCookieHelp(cookiePermission: boolean, onCookieHelp?: () => void | Promise<void>): Promise<void> {
  if (cookiePermission || onCookieHelp === undefined) return;
  try {
    await onCookieHelp();
  } catch {
    // A closed page must not interrupt the browser's download.
  }
}

/** The browser finishes the file; a download that is still running is filed when it ends. */
async function keepAndFile(item: chrome.downloads.DownloadItem, browser: Browser): Promise<State> {
  const done = fileWhenDone(item, browser, bridgeOf(browser));
  if (item.state !== "in_progress") await done;
  return next("seen", "browser_done");
}

export async function handle(
  item: chrome.downloads.DownloadItem,
  browser: Browser,
  onCookieHelp?: () => void | Promise<void>,
): Promise<State> {
  const link = linkOf(item);
  const kind = route(item, knownOnce(item));
  if (kind === "browser") return item.state === "complete" ? next("seen", "browser_done") : next("seen", "refused");
  if (kind === "browser_then_file") return keepAndFile(item, browser);
  let cookiePermission = true;
  const readContext = async () => {
    const context = await contextFor({ ...item, finalUrl: link });
    cookiePermission = context.cookiePermission;
    return context;
  };

  const startedAt = Date.now();
  const baseDeadline = startedAt + DATA_LIMIT_MS;
  await saveEntry({ id: item.id, captureId: null, state: "seen", deadline: baseDeadline });

  const bridge = bridgeOf(browser);
  const wasReady = bridge.engineReady();
  const tools = {
    call: bridge.call.bind(bridge),
    pause: (id: number) => browser.downloads.pause(id),
    resume: (id: number) => browser.downloads.resume(id),
  };
  const capture = await offerDownload(tools, { ...item, finalUrl: link }, readContext);
  if (capture === null) {
    const returned = next("seen", "refused");
    await saveEntry({ id: item.id, captureId: null, state: returned, deadline: baseDeadline });
    return returned;
  }

  const limit = !wasReady && bridge.startedEngine() ? START_LIMIT_MS : DATA_LIMIT_MS;
  const deadline = startedAt + limit;
  if (capture.state === "refused") {
    await tellCookieHelp(cookiePermission, onCookieHelp);
    return finish({ id: item.id, captureId: capture.id, state: "seen", deadline }, "refused", browser);
  }
  const offered: OfferedEntry = { id: item.id, captureId: capture.id, state: next("seen", "accepted"), deadline };
  if (capture.state === "receiving") return finish(offered, "receiving", browser);
  await saveEntry(offered);
  return pollCapture(offered, browser, bridge, false, cookiePermission, onCookieHelp);
}

function isPendingEntry(value: unknown): value is HandoffEntry {
  if (typeof value !== "object" || value === null) return false;
  const entry = value as Partial<HandoffEntry>;
  return (
    typeof entry.id === "number" &&
    typeof entry.deadline === "number" &&
    (entry.state === "seen" || entry.state === "offered")
  );
}

async function resumeOne(entry: HandoffEntry, browser: Browser): Promise<State> {
  if (entry.state === "offered" && typeof entry.captureId === "string") {
    return pollCapture({ ...entry, captureId: entry.captureId }, browser, bridgeOf(browser), true);
  }
  return finish(entry, "timeout", browser);
}

/** Continues non-final handoffs stored in `chrome.storage.session` after a worker restart. */
export async function resumePending(browser: Browser): Promise<Map<number, State>> {
  const results = new Map<number, State>();
  const store = sessionArea();
  if (store === undefined) return results;
  const all = await store.get(null).catch(() => ({}) as Record<string, unknown>);
  const tasks: Promise<void>[] = [];
  for (const [key, value] of Object.entries(all)) {
    if (!key.startsWith(STORAGE_PREFIX) || !isPendingEntry(value)) continue;
    tasks.push(
      resumeOne(value, browser).then((state) => {
        results.set(value.id, state);
      }),
    );
  }
  await Promise.all(tasks);
  return results;
}
