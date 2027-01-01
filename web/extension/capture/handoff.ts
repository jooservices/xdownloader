import { BridgeError, createBridge, type Bridge, type HostPort } from "../bridge/port.ts";
import type { Browser } from "../browsers/index.ts";
import { markOwnCancel } from "./cancels.ts";
import { offerDownload, type Capture } from "./offer.ts";
import { contextFor } from "./context.ts";
import { fileWhenDone, type FinishedPolicy } from "./finished.ts";
import { knownOnce, linkOf, route } from "./kinds.ts";
import {
  DEFAULT_POLICY,
  buildMiss,
  decide,
  isEngineOffError,
  nameFromLink,
  siteOf,
  type BypassKey,
  type CapturePolicy,
  type Seen,
} from "./policy.ts";

export type State = "seen" | "offered" | "confirmed" | "returned";
export type Signal = "accepted" | "receiving" | "refused" | "timeout" | "browser_done";

export interface HandoffEntry {
  id: number;
  captureId: string | null;
  state: State;
  deadline: number;
}

export interface HandoffPolicy extends FinishedPolicy {
  isKeyHeld?(key: BypassKey): boolean;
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
  markOwnCancel(id);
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

interface RefusalContext {
  cookiePermission: boolean;
  seen: Seen;
  page: string;
  onCookieHelp: (() => void | Promise<void>) | undefined;
  policy: HandoffPolicy | undefined;
}

async function reportRefused(ctx: RefusalContext): Promise<void> {
  if (ctx.cookiePermission) return;
  await ctx.policy?.reportMiss(buildMiss(ctx.seen, ctx.page, "cookie"));
  if (ctx.onCookieHelp === undefined) return;
  try {
    await ctx.onCookieHelp();
  } catch {
    // A closed page must not interrupt the browser's download.
  }
}

async function pollStep(
  entry: OfferedEntry,
  browser: Browser,
  bridge: Bridge,
  refusal?: RefusalContext,
): Promise<State | null> {
  try {
    const capture = await bridge.call<Capture>("GET", `/captures/${encodeURIComponent(entry.captureId)}`);
    if (capture.state === "receiving") return finish(entry, "receiving", browser);
    if (capture.state === "refused") {
      if (refusal !== undefined) await reportRefused(refusal);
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
  refusal?: RefusalContext,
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
        const decided = await pollStep(entry, browser, bridge, refusal);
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

function itemName(item: chrome.downloads.DownloadItem, link: string): string {
  const parts = (item.filename ?? "").split(/[\\/]/);
  const cleaned = parts[parts.length - 1]!.replace(/\.(crdownload|part)$/i, "");
  return cleaned === "" ? nameFromLink(link) : cleaned;
}

function seenForItem(item: chrome.downloads.DownloadItem, link: string, once: boolean, keyHeld: boolean): Seen {
  return {
    link,
    site: siteOf(link),
    name: itemName(item, link),
    content_type: item.mime ?? null,
    size: item.fileSize !== undefined && item.fileSize > 0 ? item.fileSize : null,
    method: "GET",
    private: item.incognito ?? false,
    key_held: keyHeld,
    inline: false,
    once,
  };
}

/** The browser finishes the file; a download that is still running is filed when it ends. */
async function keepAndFile(
  item: chrome.downloads.DownloadItem,
  browser: Browser,
  policy?: HandoffPolicy,
): Promise<State> {
  const done = fileWhenDone(item, browser, bridgeOf(browser), policy);
  if (item.state !== "in_progress") await done;
  return next("seen", "browser_done");
}

async function handleBrowserThenFile(
  item: chrome.downloads.DownloadItem,
  browser: Browser,
  rules: CapturePolicy,
  seen: Seen,
  policy?: HandoffPolicy,
): Promise<State> {
  const page = item.referrer ?? "";
  const verdict = decide(rules, seen);
  if (verdict.kind === "leave") {
    await policy?.reportMiss(buildMiss(seen, page, verdict.reason));
    if (verdict.reason !== "once") return next("seen", "refused");
    const afterOnce = decide(rules, { ...seen, once: false });
    if (afterOnce.kind === "leave") return next("seen", "refused");
  }
  return keepAndFile(item, browser, policy);
}

async function rulesOf(policy?: HandoffPolicy): Promise<CapturePolicy> {
  return policy === undefined ? DEFAULT_POLICY : policy.current();
}

/**
 * Catches one browser download and cancels the browser's copy only after the engine reports
 * `receiving`; on every other outcome the browser keeps and finishes the download.
 */
export async function handle(
  item: chrome.downloads.DownloadItem,
  browser: Browser,
  onCookieHelp?: () => void | Promise<void>,
  policy?: HandoffPolicy,
): Promise<State> {
  const link = linkOf(item);
  const once = knownOnce(item);
  const kind = route(item, once);
  if (kind === "browser") return item.state === "complete" ? next("seen", "browser_done") : next("seen", "refused");
  const rules = await rulesOf(policy);
  const seen = seenForItem(item, link, once, policy?.isKeyHeld?.(rules.bypass_key) ?? false);
  if (kind === "browser_then_file") return handleBrowserThenFile(item, browser, rules, seen, policy);
  const verdict = decide(rules, seen);
  const page = item.referrer ?? "";
  if (verdict.kind === "leave") {
    await policy?.reportMiss(buildMiss(seen, page, verdict.reason));
    return next("seen", "refused");
  }
  return offerAndFollow(item, browser, link, seen, page, onCookieHelp, policy);
}

async function offerAndFollow(
  item: chrome.downloads.DownloadItem,
  browser: Browser,
  link: string,
  seen: Seen,
  page: string,
  onCookieHelp?: () => void | Promise<void>,
  policy?: HandoffPolicy,
): Promise<State> {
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
  let engineOff = false;
  const tools = {
    call: async <T>(method: string, path: string, body?: unknown, headers?: [string, string][]): Promise<T> => {
      try {
        return await bridge.call<T>(method, path, body, headers);
      } catch (error) {
        if (isEngineOffError(error)) engineOff = true;
        throw error;
      }
    },
    pause: (id: number) => browser.downloads.pause(id),
    resume: (id: number) => browser.downloads.resume(id),
  };
  const capture = await offerDownload(tools, { ...item, finalUrl: link }, readContext);
  if (capture === null) {
    if (engineOff) await policy?.recordEngineOff(buildMiss(seen, page, "engine_off"));
    const returned = next("seen", "refused");
    await saveEntry({ id: item.id, captureId: null, state: returned, deadline: baseDeadline });
    return returned;
  }

  const limit = !wasReady && bridge.startedEngine() ? START_LIMIT_MS : DATA_LIMIT_MS;
  const deadline = startedAt + limit;
  const refusal: RefusalContext = { cookiePermission, seen, page, onCookieHelp, policy };
  if (capture.state === "refused") {
    await reportRefused(refusal);
    return finish({ id: item.id, captureId: capture.id, state: "seen", deadline }, "refused", browser);
  }
  const offered: OfferedEntry = { id: item.id, captureId: capture.id, state: next("seen", "accepted"), deadline };
  if (capture.state === "receiving") return finish(offered, "receiving", browser);
  await saveEntry(offered);
  return pollCapture(offered, browser, bridge, false, refusal);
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
