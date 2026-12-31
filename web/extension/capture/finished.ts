import type { Bridge } from "../bridge/port.ts";
import type { Browser } from "../browsers/index.ts";
import { captureKey } from "./key.ts";
import { finishedInput, knownOnce, linkOf } from "./kinds.ts";

type Item = chrome.downloads.DownloadItem;

const filed = new WeakMap<Browser, Set<number>>();

function filedOf(browser: Browser): Set<number> {
  const existing = filed.get(browser);
  if (existing !== undefined) return existing;
  const created = new Set<number>();
  filed.set(browser, created);
  return created;
}

async function refresh(item: Item, downloads: Browser["downloads"]): Promise<Item> {
  const found = await downloads.search({ id: item.id }).catch(() => []);
  return { ...item, ...found[0] };
}

/** A finished file has a path and a whole size; an interrupted one is as big as what arrived. */
function fileOf(item: Item): { path: string; size: number } | null {
  const size = item.state === "complete" ? item.fileSize : item.bytesReceived;
  if (!item.filename || size === undefined || !Number.isInteger(size) || size < 0) return null;
  return { path: item.filename, size };
}

async function post(item: Item, bridge: Bridge): Promise<boolean> {
  const file = fileOf(item);
  if (file === null) return false;
  try {
    const key = await captureKey("GET", linkOf(item), null);
    await bridge.call("POST", "/captures", finishedInput(item, file.path, file.size), [["Idempotency-Key", key]]);
    return true;
  } catch {
    return false;
  }
}

async function fileOnce(item: Item, browser: Browser, bridge: Bridge): Promise<void> {
  const ids = filedOf(browser);
  if (ids.has(item.id)) return;
  ids.add(item.id);
  if (!(await post(item, bridge))) ids.delete(item.id);
}

/**
 * Lets the browser finish the download, then tells the app about the finished file. Nothing is
 * requested again and the browser keeps its file. Resolves when the download has ended.
 */
export function fileWhenDone(item: Item, browser: Browser, bridge: Bridge): Promise<void> {
  const { downloads } = browser;
  return new Promise<void>((resolve) => {
    let settled = false;
    const onChanged = (delta: chrome.downloads.DownloadDelta): void => {
      if (delta.id === item.id && delta.state !== undefined) void check();
    };
    const check = async (): Promise<void> => {
      const fresh = await refresh(item, downloads);
      if (settled || fresh.state === "in_progress") return;
      settled = true;
      downloads.onChanged.removeListener(onChanged);
      if (fresh.state === "complete" || knownOnce(fresh)) await fileOnce(fresh, browser, bridge);
      resolve();
    };
    downloads.onChanged.addListener(onChanged);
    void check();
  });
}

/** Calls back for a download that stopped with a 403 after the browser had data: a link that works once. */
export function watchOnce(browser: Browser, onOnce: (item: Item) => void): void {
  browser.downloads.onChanged.addListener((delta) => {
    if (delta.error?.current !== "SERVER_FORBIDDEN") return;
    void browser.downloads.search({ id: delta.id }).then(
      (found) => {
        const item = found[0];
        if (item !== undefined && knownOnce(item)) onOnce(item);
      },
      () => undefined,
    );
  });
}
