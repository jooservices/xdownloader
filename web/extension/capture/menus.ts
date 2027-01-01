import { ENGINE_ORIGIN, NOTICE_MS } from "./notice.ts";
import type { Header, RequestContextSource } from "./context.ts";
import { collectImages, imagesHtml, resolveImages, type PageImage } from "./images.ts";

/** The entries of the context menu, in the order they are shown. */
export const menus = ["link", "image", "selection", "page", "images", "tabs"] as const;
export type MenuKind = (typeof menus)[number];

export const MENU_TITLES: Record<MenuKind, string> = {
  link: "Tải link này",
  image: "Tải ảnh này",
  selection: "Tải link trong phần chọn",
  page: "Tải mọi link trên trang",
  images: "Tải mọi ảnh trên trang",
  tabs: "Tải link từ mọi tab",
};

/** Where each entry is offered; the page, images and tabs entries are offered everywhere. */
const CONTEXTS: Record<MenuKind, string[]> = {
  link: ["link"],
  image: ["image"],
  selection: ["selection"],
  page: ["all"],
  images: ["all"],
  tabs: ["all"],
};

export const NO_LINKS_IN_SELECTION = "Không có link nào trong phần chọn";
export const NO_IMAGES_ON_PAGE = "Không có ảnh nào trên trang";
export const NOTHING_TO_DOWNLOAD = "Không có link nào để tải";
export const NO_TABS_PERMISSION = "Cần quyền xem danh sách tab để lấy link từ mọi tab";
export const SEND_FAILED = "Không gửi được link tới app";

/** The question of the background to the content script of a tab, and the notice it asks to show. */
export const PAGE_QUERY = "menu-page-query";
export const NOTICE_COMMAND = "menu-notice";

const TEXT_LINK = /https?:\/\/[^\s<>"'`]+/gi;
const TRAILING = /[.,;:!?)\]}]+$/;

/** The web addresses that are written in a text, without the punctuation that ends a sentence. */
export function textLinks(text: string): string[] {
  return (text.match(TEXT_LINK) ?? []).map((found) => found.replace(TRAILING, ""));
}

/** The different web addresses of a list, as the browser writes them, in the order they first appear. */
export function uniqueLinks(links: string[]): string[] {
  const seen = new Set<string>();
  for (const link of links) {
    if (!URL.canParse(link)) continue;
    const url = new URL(link);
    if (url.protocol === "http:" || url.protocol === "https:") seen.add(url.href);
  }
  return [...seen];
}

function anchorsIn(range: Range): string[] {
  const anchors = Array.from(document.querySelectorAll<HTMLAnchorElement>("a[href]"));
  return anchors.filter((anchor) => range.intersectsNode(anchor)).map((anchor) => anchor.href);
}

/** The different links of a marked part of a page: its anchors, and the addresses written in its text. */
export function linksIn(range: Range): string[] {
  return uniqueLinks([...anchorsIn(range), ...textLinks(range.toString())]);
}

/** The HTML, images, or marked links of a page, for the background; undefined for any other message. */
export function answerPageQuery(
  message: unknown,
  doc: Document,
): { links: string[] } | { html: string } | { images: PageImage[]; title: string } | undefined {
  const row = message as { type?: unknown; what?: unknown } | null;
  if (row?.type !== PAGE_QUERY) return undefined;
  if (row.what === "html") return { html: doc.documentElement.outerHTML };
  if (row.what === "images") return { images: collectImages(doc), title: doc.title };
  if (row.what !== "selection") return undefined;
  const selection = doc.getSelection();
  if (selection === null) return { links: [] };
  const ranges = Array.from({ length: selection.rangeCount }, (_, index) => selection.getRangeAt(index));
  return { links: uniqueLinks(ranges.flatMap(linksIn)) };
}

/** Shows a short status in the page, in place of the one before. */
export function showNotice(doc: Document, text: string): void {
  doc.querySelector("[data-xdownloader-notice]")?.remove();
  const box = doc.createElement("div");
  box.setAttribute("data-xdownloader-notice", "");
  box.setAttribute("role", "status");
  box.textContent = text;
  box.style.cssText =
    "position:fixed;top:12px;right:12px;z-index:2147483647;max-width:370px;padding:10px 14px;border-radius:8px;background:#1f2430;color:#fff;font:14px system-ui,sans-serif;box-shadow:0 4px 16px rgba(0,0,0,.3)";
  doc.body.append(box);
  setTimeout(() => box.remove(), NOTICE_MS);
}

/** Serves the messages of the background in the content script of a page. */
export function answerMenuMessage(message: unknown, doc: Document, respond: (answer: unknown) => void): void {
  const row = message as { type?: unknown; text?: unknown } | null;
  if (row?.type === NOTICE_COMMAND && typeof row.text === "string") {
    showNotice(doc, row.text);
    respond({});
    return;
  }
  const answer = answerPageQuery(message, doc);
  if (answer !== undefined) respond(answer);
}

/** The address of V24 that lists one resolution. */
export function viewOfResolution(id: string, origin: string | undefined): string {
  return `${origin ?? ENGINE_ORIGIN}/downloads/add/files?id=${encodeURIComponent(id)}`;
}

export interface TabFacts {
  id?: number | undefined;
  url?: string | undefined;
  incognito?: boolean | undefined;
}

/** What the browser tells about the click. */
export interface ClickFacts {
  linkUrl?: string | undefined;
  srcUrl?: string | undefined;
  pageUrl?: string | undefined;
  selectionText?: string | undefined;
}

export type MenuPermission = "contextMenus" | "tabs";

/** What the menu needs of the browser and of the engine. */
export interface MenuTools {
  /** Whether an optional permission is granted now (permissions.contains). */
  has(permission: MenuPermission): Promise<boolean>;
  /** Asks for a permission; only works inside a click of the user. */
  request(permission: MenuPermission): Promise<boolean>;
  create(entry: { id: MenuKind; title: string; contexts: string[] }): void;
  tabs(): Promise<TabFacts[]>;
  /** Asks the content script of a tab; rejects when the tab has none. */
  askPage(tabId: number, query: { type: string; what: "selection" | "html" | "images" }): Promise<unknown>;
  /** Shows a notice in the tab; rejects when the tab cannot show one. */
  tell(tabId: number, text: string): Promise<void>;
  call<T>(method: string, path: string, body?: unknown): Promise<T>;
  headers(source: RequestContextSource): Promise<Header[]>;
  open(url: string): void;
  engineOrigin(): string | undefined;
  /** Records a coded diagnostic event (for example `image.fallback`); never receives private URLs. */
  log?(code: string): void;
}

/** The subset of menu tools needed to execute one menu action (everything except registering menu items). */
export type RunMenuTools = Omit<MenuTools, "create">;

type Body = { links: string[]; headers?: Header[]; html?: string };
type Plan = { body: Body } | { say: string };

/** Makes the entries of the menu; false when the browser does not allow a menu. */
export async function registerMenus(tools: MenuTools): Promise<boolean> {
  if (!(await tools.has("contextMenus"))) return false;
  for (const id of menus) tools.create({ id, title: MENU_TITLES[id], contexts: CONTEXTS[id] });
  return true;
}

async function oneLink(link: string | undefined, info: ClickFacts, tab: TabFacts, tools: RunMenuTools): Promise<Plan> {
  const links = uniqueLinks([link ?? ""]);
  const [first] = links;
  if (first === undefined) return { say: NOTHING_TO_DOWNLOAD };
  const source = { url: first, finalUrl: "", referrer: info.pageUrl ?? "", incognito: tab.incognito === true };
  const headers = await tools.headers(source);
  return { body: headers.length > 0 ? { links, headers } : { links } };
}

async function askTab(tab: TabFacts, what: "selection" | "html" | "images", tools: RunMenuTools): Promise<Record<string, unknown>> {
  if (tab.id === undefined) return {};
  const answer = await tools.askPage(tab.id, { type: PAGE_QUERY, what }).catch(() => undefined);
  return (answer ?? {}) as Record<string, unknown>;
}

async function ofSelection(info: ClickFacts, tab: TabFacts, tools: RunMenuTools): Promise<Plan> {
  const answer = await askTab(tab, "selection", tools);
  const fromPage = Array.isArray(answer.links) ? uniqueLinks(answer.links.filter((row): row is string => typeof row === "string")) : [];
  const links = fromPage.length > 0 ? fromPage : uniqueLinks(textLinks(info.selectionText ?? ""));
  return links.length === 0 ? { say: NO_LINKS_IN_SELECTION } : { body: { links } };
}

async function ofPage(info: ClickFacts, tab: TabFacts, tools: RunMenuTools): Promise<Plan> {
  const links = uniqueLinks([info.pageUrl ?? tab.url ?? ""]);
  if (links.length === 0) return { say: NOTHING_TO_DOWNLOAD };
  const answer = await askTab(tab, "html", tools);
  return { body: typeof answer.html === "string" ? { links, html: answer.html } : { links } };
}

function httpText(value: unknown): string | undefined {
  return typeof value === "string" ? uniqueLinks([value])[0] : undefined;
}

function parsePageImage(row: unknown): PageImage | undefined {
  if (row === null || typeof row !== "object") return undefined;
  const item = row as { url?: unknown; visible?: unknown; alt?: unknown };
  const url = httpText(item.url);
  if (url === undefined) return undefined;
  const result: PageImage = { url };
  const visible = httpText(item.visible);
  if (visible !== undefined && visible !== url) result.visible = visible;
  if (typeof item.alt === "string" && item.alt.length > 0) result.alt = item.alt;
  return result;
}

async function ofImages(info: ClickFacts, tab: TabFacts, tools: RunMenuTools): Promise<Plan> {
  const links = uniqueLinks([info.pageUrl ?? tab.url ?? ""]);
  if (links.length === 0) return { say: NOTHING_TO_DOWNLOAD };
  const answer = await askTab(tab, "images", tools);
  const raw = Array.isArray(answer.images) ? answer.images : [];
  const found = raw.map(parsePageImage).filter((item): item is PageImage => item !== undefined);
  if (found.length === 0) return { say: NO_IMAGES_ON_PAGE };
  const resolved = await resolveImages(found, {
    call: tools.call,
    log: (code) => tools.log?.(code),
  });
  const title = typeof answer.title === "string" ? answer.title : "";
  return { body: { links, html: imagesHtml(resolved, title) } };
}

async function mayListTabs(tools: RunMenuTools): Promise<boolean> {
  return (await tools.has("tabs")) || tools.request("tabs");
}

async function ofTabs(tab: TabFacts, tools: RunMenuTools): Promise<Plan> {
  if (!(await mayListTabs(tools))) return { say: NO_TABS_PERMISSION };
  const open = await tools.tabs().catch((): TabFacts[] => []);
  const links = uniqueLinks(open.filter((row) => (row.incognito === true) === (tab.incognito === true)).map((row) => row.url ?? ""));
  return links.length === 0 ? { say: NOTHING_TO_DOWNLOAD } : { body: { links } };
}

function plan(kind: MenuKind, info: ClickFacts, tab: TabFacts, tools: RunMenuTools): Promise<Plan> {
  if (kind === "link") return oneLink(info.linkUrl, info, tab, tools);
  if (kind === "image") return oneLink(info.srcUrl, info, tab, tools);
  if (kind === "selection") return ofSelection(info, tab, tools);
  if (kind === "page") return ofPage(info, tab, tools);
  if (kind === "images") return ofImages(info, tab, tools);
  return ofTabs(tab, tools);
}

async function say(tab: TabFacts, text: string, tools: RunMenuTools): Promise<void> {
  if (tab.id !== undefined) await tools.tell(tab.id, text).catch(() => undefined);
}

/**
 * Sends what a menu entry chose to the engine with POST /resolutions (the path of the rescan of V24)
 * and opens V24 on the answer. A list that is empty, a refusal or an engine that is off is said in the tab.
 */
export async function runMenu(kind: MenuKind, info: ClickFacts, tab: TabFacts, tools: RunMenuTools): Promise<void> {
  const chosen = await plan(kind, info, tab, tools);
  if ("say" in chosen) return say(tab, chosen.say, tools);
  const made = await tools.call<{ id?: unknown }>("POST", "/resolutions", chosen.body).catch(() => undefined);
  if (typeof made?.id !== "string") return say(tab, SEND_FAILED, tools);
  tools.open(viewOfResolution(made.id, tools.engineOrigin()));
}
