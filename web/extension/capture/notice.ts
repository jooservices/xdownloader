// The small notice after the engine has taken a download (V68).
// The handoff in handoff.ts already decides confirmed / returned. This module only
// reads that record and gives a confirmed download back to the browser.

export const NOTICE_MS = 6_000;
export const UNREACHABLE_MS = 5_000;
export const HEALTH_GAP_MS = 1_000;
/** The usual engine port, used only when the host cannot report a known engine port. */
export const ENGINE_ORIGIN = "http://127.0.0.1:17480";
export const SKIP_KEY = "return-skip";
const HANDOFF_PREFIX = "handoff:";

export type Language = "vi" | "en";
export type Scheme = "light" | "dark";

export interface Words {
  title: string;
  view: string;
  browser: string;
  lost: string;
  cookieHelp: string;
}

export interface NoticeFacts {
  downloadId: string;
  name: string;
  size: number | null;
  link: string;
  method: string;
  once: boolean;
  revision: number | null;
  shownAt: number;
}

export interface CaughtModel extends NoticeFacts {
  language: Language;
  scheme: Scheme;
  unreachable: boolean;
}

export interface ShowWire {
  type: "show";
  notice: NoticeFacts;
}

export interface HealthWire {
  type: "health";
  unreachable: boolean;
}

export interface HideWire {
  type: "hide";
  downloadId: string;
}

export interface CookieHelpWire {
  type: "cookie-help";
}

export type HostWire = ShowWire | HealthWire | HideWire | CookieHelpWire;

export interface Seed {
  name: string;
  size: number | null;
  link: string;
  method: string;
  once: boolean;
  shownAt: number;
}

export interface Health {
  since: number | null;
  unreachable: boolean;
}

export interface HandState {
  downloadId: string;
  link: string;
  revision: number;
  browserStarted: boolean;
}

export interface Caller {
  call<T>(method: string, path: string, body?: unknown, headers?: [string, string][]): Promise<T>;
}

export interface SessionArea {
  get(keys: string | string[] | null): Promise<Record<string, unknown>>;
  set(items: Record<string, unknown>): Promise<void>;
}

export interface ReturnTools {
  call: Caller["call"];
  download(link: string): Promise<number>;
  remember(link: string): Promise<void>;
  forget(link: string): Promise<void>;
}

interface DownloadRow {
  id: string;
  name: string;
  size: number | null;
  url: string;
  revision: number;
}

const COPY: Record<Language, Words> = {
  vi: {
    title: "Đang tải bằng app",
    view: "Xem",
    browser: "Để trình duyệt tải",
    lost: "App không liên lạc được. Không mất gì; thao tác cần app tạm khóa.",
    cookieHelp: "Hãy cấp quyền Cookie và quyền truy cập trang web này trong cài đặt tiện ích để hỗ trợ tải tệp cần đăng nhập.",
  },
  en: {
    title: "Downloading with the app",
    view: "View",
    browser: "Let the browser do it",
    lost: "The app cannot be reached. Nothing is lost; actions that need it are off.",
    cookieHelp: "Grant the Cookie permission and access to this site in extension settings to help with downloads that need sign-in.",
  },
};

export function words(language: Language): Words {
  return COPY[language];
}

export function languageOf(tag: string): Language {
  return tag.toLowerCase().startsWith("en") ? "en" : "vi";
}

export function schemeOf(dark: boolean): Scheme {
  return dark ? "dark" : "light";
}

/** Hidden for a POST and for a link that works only once: downloading it again would lose the file. */
export function handBackShown(method: string, once: boolean, link: string): boolean {
  return link !== "" && method.toUpperCase() !== "POST" && !once;
}

export function detailLine(name: string, size: number | null, language: Language): string {
  if (name === "") return "";
  if (size === null) return name;
  return `${name} · ${sizeLabel(size, language)}`;
}

export function viewAddress(downloadId: string, origin = ENGINE_ORIGIN): string {
  if (downloadId === "") return `${origin}/downloads`;
  return `${origin}/downloads/${encodeURIComponent(downloadId)}/overview`;
}

export function quoteRevision(revision: number): string {
  return `"${String(revision)}"`;
}

export function baseName(filename: string): string {
  const slash = Math.max(filename.lastIndexOf("/"), filename.lastIndexOf("\\"));
  return slash < 0 ? filename : filename.slice(slash + 1);
}

export function knownSize(fileSize: number): number | null {
  return fileSize > 0 ? fileSize : null;
}

/** Milliseconds to keep the notice, or null while the engine cannot be reached (the notice stays). */
export function visibleFor(shownAt: number, now: number, unreachable: boolean): number | null {
  if (unreachable) return null;
  const left = NOTICE_MS - (now - shownAt);
  return left > 0 ? left : NOTICE_MS;
}

export function noteHealth(since: number | null, ok: boolean, now: number): Health {
  if (ok) return { since: null, unreachable: false };
  const failedSince = since ?? now;
  return { since: failedSince, unreachable: now - failedSince >= UNREACHABLE_MS };
}

export function samePage(href: string, referrer: string): boolean {
  if (referrer === "") return false;
  try {
    const page = new URL(href);
    const from = new URL(referrer);
    return page.origin === from.origin && page.pathname === from.pathname && page.search === from.search;
  } catch {
    return href === referrer;
  }
}

export function chooseTab(
  pages: { tabId: number; href: string }[],
  referrer: string,
  activeId: number | null,
): number | null {
  const match = pages.find((page) => samePage(page.href, referrer));
  if (match !== undefined) return match.tabId;
  return activeId;
}

export function takeSkip(urls: string[], link: string): { taken: boolean; urls: string[] } {
  if (!urls.includes(link)) return { taken: false, urls };
  return { taken: true, urls: urls.filter((item) => item !== link) };
}

export function readSkips(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is string => typeof item === "string");
}

export function readCaptureId(stored: unknown): string | null {
  if (typeof stored !== "object" || stored === null) return null;
  const captureId = (stored as { captureId?: unknown }).captureId;
  return typeof captureId === "string" ? captureId : null;
}

export function handoffKey(browserId: number): string {
  return `${HANDOFF_PREFIX}${String(browserId)}`;
}

export function decorate(facts: NoticeFacts, language: Language, scheme: Scheme, unreachable: boolean): CaughtModel {
  return { ...facts, language, scheme, unreachable };
}

export function sampleFacts(): NoticeFacts {
  return {
    downloadId: "dl_sample",
    name: "node-v24.11.0-x64.msi",
    size: 31_000_000,
    link: "https://nodejs.org/dist/v24.11.0/node-v24.11.0-x64.msi",
    method: "GET",
    once: false,
    revision: 1,
    shownAt: 0,
  };
}

export function sampleNotice(language: Language, scheme: Scheme): CaughtModel {
  return decorate(sampleFacts(), language, scheme, false);
}

export function seedFromItem(
  item: { filename?: string; fileSize?: number; finalUrl?: string; url: string },
  shownAt: number,
): Seed {
  return {
    name: baseName(item.filename ?? ""),
    size: knownSize(item.fileSize ?? -1),
    link: item.finalUrl || item.url,
    method: "GET",
    once: false,
    shownAt,
  };
}

export function noticeFacts(value: unknown): NoticeFacts | null {
  if (typeof value !== "object" || value === null) return null;
  const row = value as Record<string, unknown>;
  if (!textFields(row) || !numberFields(row)) return null;
  return {
    downloadId: row.downloadId as string,
    name: row.name as string,
    link: row.link as string,
    method: row.method as string,
    once: row.once as boolean,
    shownAt: row.shownAt as number,
    revision: row.revision as number | null,
    size: row.size as number | null,
  };
}

export async function loadNotice(call: Caller["call"], captureId: string, seed: Seed): Promise<NoticeFacts> {
  const base = seedNotice(seed);
  try {
    const capture = await call<{ download_id?: unknown }>("GET", `/captures/${encodeURIComponent(captureId)}`);
    if (typeof capture.download_id !== "string") return base;
    const download = readDownload(await call<unknown>("GET", `/downloads/${encodeURIComponent(capture.download_id)}`));
    if (download === null) return { ...base, downloadId: capture.download_id };
    return {
      ...base,
      downloadId: download.id,
      name: download.name,
      size: download.size,
      link: download.url,
      revision: download.revision,
    };
  } catch {
    return base;
  }
}

export async function noticeForConfirmed(
  area: SessionArea,
  call: Caller["call"],
  browserId: number,
  seed: Seed,
): Promise<NoticeFacts | null> {
  const key = handoffKey(browserId);
  try {
    const stored = await area.get(key);
    const captureId = readCaptureId(stored[key]);
    if (captureId === null) return null;
    return await loadNotice(call, captureId, seed);
  } catch {
    return null;
  }
}

/**
 * The browser is asked to download before the engine deletes its copy.
 * A browser that refuses leaves the engine file where it is, so nothing is lost.
 * The link is marked first so the handoff does not catch this download.
 */
export async function returnToBrowser(hand: HandState, tools: ReturnTools): Promise<HandState & { removed: boolean }> {
  const started = await ensureBrowser(hand, tools);
  if (!started.browserStarted) return { ...started, removed: false };
  if (await deleteFiles(tools.call, started.downloadId, started.revision)) return { ...started, removed: true };
  const revision = await freshRevision(tools.call, started.downloadId);
  if (revision === null) return { ...started, removed: false };
  const removed = await deleteFiles(tools.call, started.downloadId, revision);
  return { ...started, revision, removed };
}

export function raceTimeout(ms: number, work: Promise<boolean>): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    void work.then(
      (ok) => {
        clearTimeout(timer);
        resolve(ok);
      },
      () => {
        clearTimeout(timer);
        resolve(false);
      },
    );
  });
}

function ping(call: Caller["call"]): Promise<boolean> {
  return Promise.resolve()
    .then(() => call("GET", "/health"))
    .then(
      () => true,
      () => false,
    );
}

export async function probeHealth(call: Caller["call"], since: number | null): Promise<Health> {
  const started = Date.now();
  const ok = await raceTimeout(UNREACHABLE_MS, ping(call));
  return noteHealth(ok ? since : (since ?? started), ok, Date.now());
}

export async function watchHealth(
  active: () => boolean,
  call: Caller["call"],
  onTick: (health: Health) => void,
  wait: (ms: number) => Promise<void>,
): Promise<void> {
  let since: number | null = null;
  while (active()) {
    const health = await probeHealth(call, since);
    since = health.since;
    onTick(health);
    if (!active()) return;
    await wait(HEALTH_GAP_MS);
  }
}

export async function rememberSkip(area: SessionArea, link: string): Promise<void> {
  const urls = await skipList(area);
  if (urls.includes(link)) return;
  urls.push(link);
  await area.set({ [SKIP_KEY]: urls });
}

export async function forgetSkip(area: SessionArea, link: string): Promise<void> {
  const taken = takeSkip(await skipList(area), link);
  if (!taken.taken) return;
  await area.set({ [SKIP_KEY]: taken.urls });
}

export async function consumeDownload(
  area: SessionArea | undefined,
  item: { url: string; finalUrl?: string },
): Promise<boolean> {
  if (area === undefined) return false;
  try {
    const link = item.finalUrl || item.url;
    if (await consumeSkip(area, link)) return true;
    if (link === item.url) return false;
    return await consumeSkip(area, item.url);
  } catch {
    return false;
  }
}

async function consumeSkip(area: SessionArea, link: string): Promise<boolean> {
  const taken = takeSkip(await skipList(area), link);
  if (!taken.taken) return false;
  await area.set({ [SKIP_KEY]: taken.urls });
  return true;
}

async function skipList(area: SessionArea): Promise<string[]> {
  const stored = await area.get(SKIP_KEY);
  return readSkips(stored[SKIP_KEY]);
}

function seedNotice(seed: Seed): NoticeFacts {
  return { downloadId: "", revision: null, ...seed };
}

function textFields(row: Record<string, unknown>): boolean {
  return (
    typeof row.downloadId === "string" &&
    typeof row.name === "string" &&
    typeof row.link === "string" &&
    typeof row.method === "string"
  );
}

function numberFields(row: Record<string, unknown>): boolean {
  return (
    typeof row.once === "boolean" &&
    typeof row.shownAt === "number" &&
    (typeof row.revision === "number" || row.revision === null) &&
    (typeof row.size === "number" || row.size === null)
  );
}

export function readDownload(body: unknown): DownloadRow | null {
  if (typeof body !== "object" || body === null) return null;
  const row = body as Record<string, unknown>;
  if (typeof row.id !== "string") return null;
  if (typeof row.name !== "string") return null;
  if (typeof row.url !== "string") return null;
  if (typeof row.revision !== "number") return null;
  return {
    id: row.id,
    name: row.name,
    size: typeof row.size === "number" ? row.size : null,
    url: row.url,
    revision: row.revision,
  };
}

async function ensureBrowser(hand: HandState, tools: ReturnTools): Promise<HandState> {
  if (hand.browserStarted) return hand;
  try {
    await tools.remember(hand.link);
  } catch {
    return hand;
  }
  try {
    await tools.download(hand.link);
  } catch {
    await forgetQuiet(tools, hand.link);
    return hand;
  }
  return { ...hand, browserStarted: true };
}

async function forgetQuiet(tools: ReturnTools, link: string): Promise<void> {
  try {
    await tools.forget(link);
  } catch {
    // The mark may stay. One later download of this link is left with the browser.
  }
}

async function deleteFiles(call: Caller["call"], id: string, revision: number): Promise<boolean> {
  try {
    await call("DELETE", `/downloads/${encodeURIComponent(id)}?files=delete`, undefined, [
      ["If-Match", quoteRevision(revision)],
    ]);
    return true;
  } catch {
    return false;
  }
}

async function freshRevision(call: Caller["call"], id: string): Promise<number | null> {
  try {
    return readDownload(await call<unknown>("GET", `/downloads/${encodeURIComponent(id)}`))?.revision ?? null;
  } catch {
    return null;
  }
}

function locale(language: Language): string {
  return language === "vi" ? "vi-VN" : "en-US";
}

function scaleOf(bytes: number): { step: number; unit: string; digits: number } {
  if (bytes >= 1_000_000_000_000) return { step: 1_000_000_000_000, unit: "TB", digits: 1 };
  if (bytes >= 1_000_000_000) return { step: 1_000_000_000, unit: "GB", digits: 1 };
  if (bytes >= 1_000_000) return { step: 1_000_000, unit: "MB", digits: 1 };
  if (bytes >= 1000) return { step: 1000, unit: "KB", digits: 1 };
  return { step: 1, unit: "B", digits: 0 };
}

export function sizeLabel(bytes: number, language: Language): string {
  const scale = scaleOf(bytes);
  const text = new Intl.NumberFormat(locale(language), { maximumFractionDigits: scale.digits }).format(bytes / scale.step);
  return `${text} ${scale.unit}`;
}
