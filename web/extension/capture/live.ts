import type { ModifierKeys } from "./policy.ts";
import {
  HEALTH_GAP_MS,
  type Caller,
  type HandState,
  type Health,
  type HostWire,
  type NoticeFacts,
  type SessionArea,
  chooseTab,
  consumeDownload,
  forgetSkip,
  noticeForConfirmed,
  probeHealth,
  raceTimeout,
  rememberSkip,
  returnToBrowser,
  seedFromItem,
  viewAddress,
} from "./notice.ts";

export type { SessionArea } from "./notice.ts";

export interface CaughtItem {
  id: number;
  url: string;
  finalUrl?: string;
  filename?: string;
  fileSize?: number;
  referrer?: string;
}

export interface LivePort {
  name: string;
  sender?: { tab?: { id?: number | undefined } };
  postMessage(message: HostWire): void;
  onMessage: { addListener(callback: (message: unknown) => void | Promise<void>): void };
  onDisconnect: { addListener(callback: () => void): void };
}

export interface LiveDeps {
  call: Caller["call"];
  engineOrigin(): string | undefined;
  session(): SessionArea | undefined;
  download(link: string): Promise<number>;
  open(url: string): void;
  activeTab(): Promise<Array<{ id?: number | undefined }>>;
  onConnect: { addListener(listener: (port: LivePort) => void): void };
  onBypass?(keys: ModifierKeys): void;
  now(): number;
  wait(ms: number): Promise<void>;
}

const SESSION_MS = 1_500;

export interface CaughtLive {
  accept(item: CaughtItem, handle: () => Promise<string>): Promise<void>;
  afterResume(ids: number[]): Promise<void>;
  cookieHelp(item: CaughtItem): Promise<void>;
}

interface Shown {
  tabId: number;
  facts: NoticeFacts;
  hand: HandState | null;
}

interface PageRecord {
  href: string;
  port: LivePort;
}

type PageWire =
  | { type: "ready"; href: string }
  | { type: "view" | "browser"; downloadId: string }
  | ({ type: "bypass" } & ModifierKeys);

export function installCaught(deps: LiveDeps): CaughtLive {
  const pages = new Map<number, PageRecord>();
  const shown = new Map<string, Shown>();
  const busy = new Set<string>();
  let running = false;
  let since: number | null = null;
  let lastLost = false;

  deps.onConnect.addListener(connect);
  return { accept, afterResume, cookieHelp };

  async function cookieHelp(item: CaughtItem): Promise<void> {
    const tabId = chooseTab(listed(), item.referrer ?? "", await currentTab());
    if (tabId === null) return;
    pages.get(tabId)?.port.postMessage({ type: "cookie-help" });
  }

  function connect(port: LivePort): void {
    const tabId = tabOf(port);
    if (tabId === undefined) return;
    port.onMessage.addListener((message) => onPage(tabId, port, message));
    port.onDisconnect.addListener(() => dropPage(tabId));
  }

  async function accept(item: CaughtItem, handle: () => Promise<string>): Promise<void> {
    const skipped = await sessionSkip(item);
    console.log(`XDWL542 sessionSkip=${String(skipped)} id=${String(item.id)}`);
    if (skipped) return;
    const state = await handle();
    console.log(`XDWL542 handled state=${state}`);
    if (state !== "confirmed") return;
    await publish(item);
  }

  function sessionSkip(item: CaughtItem): Promise<boolean> {
    const area = deps.session();
    if (area === undefined) return Promise.resolve(false);
    // A session read that never answers must not swallow the download.
    return raceTimeout(SESSION_MS, consumeDownload(area, item));
  }

  async function afterResume(ids: number[]): Promise<void> {
    for (const id of ids) await publish({ id, url: "" });
  }

  async function publish(item: CaughtItem): Promise<void> {
    const area = deps.session();
    if (area === undefined) return;
    const facts = await noticeForConfirmed(area, deps.call, item.id, seedFromItem(item, deps.now()));
    if (facts === null) return;
    const tabId = chooseTab(listed(), item.referrer ?? "", await currentTab());
    if (tabId === null) return;
    shown.set(shownKey(facts, item.id), { tabId, facts, hand: toHand(facts) });
    const page = pages.get(tabId);
    if (page !== undefined) page.port.postMessage({ type: "show", notice: facts });
    kick();
  }

  async function onPage(tabId: number, port: LivePort, message: unknown): Promise<void> {
    const parsed = parsePage(message);
    if (parsed === null) return;
    if (parsed.type === "ready") {
      pages.set(tabId, { href: parsed.href, port });
      flush(tabId, port);
      return;
    }
    if (parsed.type === "bypass") {
      deps.onBypass?.({ alt: parsed.alt, ctrl: parsed.ctrl, shift: parsed.shift });
      return;
    }
    if (parsed.type === "view") {
      deps.open(viewAddress(parsed.downloadId, deps.engineOrigin()));
      return;
    }
    await handBack(parsed.downloadId);
  }

  async function handBack(downloadId: string): Promise<void> {
    if (busy.has(downloadId)) return;
    const row = shown.get(downloadId);
    if (row === undefined || row.hand === null) return;
    const area = deps.session();
    if (area === undefined) return;
    busy.add(downloadId);
    try {
      const next = await returnToBrowser(row.hand, {
        call: deps.call,
        download: deps.download,
        remember: (link) => rememberSkip(area, link),
        forget: (link) => forgetSkip(area, link),
      });
      storeHand(downloadId, row, next);
    } finally {
      busy.delete(downloadId);
    }
  }

  function storeHand(downloadId: string, row: Shown, next: HandState & { removed: boolean }): void {
    if (!next.removed) {
      shown.set(downloadId, { tabId: row.tabId, facts: row.facts, hand: kept(next) });
      return;
    }
    shown.delete(downloadId);
    post(row.tabId, { type: "hide", downloadId });
  }

  function kick(): void {
    if (running) return;
    if (shown.size === 0) return;
    running = true;
    void runHealth();
  }

  async function runHealth(): Promise<void> {
    try {
      const health = await probeHealth(deps.call, since);
      since = health.since;
      tell(health);
      if (shown.size === 0) return;
      await deps.wait(HEALTH_GAP_MS);
    } finally {
      running = false;
      if (shown.size > 0) kick();
    }
  }

  function tell(health: Health): void {
    lastLost = health.unreachable;
    for (const row of shown.values()) post(row.tabId, { type: "health", unreachable: health.unreachable });
  }

  function flush(tabId: number, port: LivePort): void {
    for (const row of shown.values()) {
      if (row.tabId === tabId) port.postMessage({ type: "show", notice: row.facts });
    }
    port.postMessage({ type: "health", unreachable: lastLost });
  }

  function dropPage(tabId: number): void {
    pages.delete(tabId);
    for (const [key, row] of shown) {
      if (row.tabId === tabId) shown.delete(key);
    }
  }

  function post(tabId: number, message: HostWire): void {
    const page = pages.get(tabId);
    if (page === undefined) return;
    page.port.postMessage(message);
  }

  function listed(): { tabId: number; href: string }[] {
    return [...pages.entries()].map(([tabId, page]) => ({ tabId, href: page.href }));
  }

  async function currentTab(): Promise<number | null> {
    try {
      const tabs = await deps.activeTab();
      const first = tabs[0];
      if (first === undefined || first.id === undefined) return null;
      return first.id;
    } catch {
      return null;
    }
  }
}

function tabOf(port: LivePort): number | undefined {
  if (port.name !== "caught") return undefined;
  const sender = port.sender;
  if (sender === undefined) return undefined;
  const tab = sender.tab;
  if (tab === undefined || tab.id === undefined) return undefined;
  return tab.id;
}

function shownKey(facts: NoticeFacts, browserId: number): string {
  if (facts.downloadId === "") return `browser:${String(browserId)}`;
  return facts.downloadId;
}

function toHand(facts: NoticeFacts): HandState | null {
  if (facts.revision === null || facts.downloadId === "") return null;
  return { downloadId: facts.downloadId, link: facts.link, revision: facts.revision, browserStarted: false };
}

function kept(next: HandState): HandState {
  return {
    downloadId: next.downloadId,
    link: next.link,
    revision: next.revision,
    browserStarted: next.browserStarted,
  };
}

function parseBypass(row: Record<string, unknown>): PageWire | null {
  if (typeof row.alt !== "boolean" || typeof row.ctrl !== "boolean" || typeof row.shift !== "boolean") return null;
  return { type: "bypass", alt: row.alt, ctrl: row.ctrl, shift: row.shift };
}

function parsePage(message: unknown): PageWire | null {
  if (typeof message !== "object" || message === null) return null;
  const row = message as Record<string, unknown>;
  if (row.type === "ready" && typeof row.href === "string") return { type: "ready", href: row.href };
  if (row.type === "bypass") return parseBypass(row);
  if (isCommand(row.type) && typeof row.downloadId === "string") return { type: row.type, downloadId: row.downloadId };
  return null;
}

function isCommand(value: unknown): value is "view" | "browser" {
  return value === "view" || value === "browser";
}
