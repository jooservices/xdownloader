import type { ScrollEnd } from "./scroll.ts";

/** The command of the page (V24) that asks the extension to scroll a page to its end and scan it again. */
export const RESCAN_COMMAND = "rescan-resolution";

/** The page after the scroll: its HTML and how the scroll stopped. */
export interface Scanned {
  html: string;
  stopped: ScrollEnd;
}

/** The new resolution of a rescan and how the scroll stopped. */
export interface Rescanned {
  id: string;
  stopped: ScrollEnd;
}

/** The part of a browser tab that the search of a page needs. */
export interface TabInfo {
  id?: number | undefined;
  url?: string | undefined;
  active?: boolean | undefined;
}

/** What the rescan needs of the browser and of the engine. */
export interface RescanTools {
  tabs(): Promise<TabInfo[]>;
  /** Scrolls the tab to its end (or to the limit) and returns its HTML and how it stopped, or undefined when it cannot. */
  scroll(tabId: number): Promise<Scanned | undefined>;
  call<T>(method: string, path: string, body?: unknown): Promise<T>;
}

function withoutFragment(url: string | undefined): string | undefined {
  if (url === undefined || !URL.canParse(url)) return undefined;
  const parsed = new URL(url);
  parsed.hash = "";
  return parsed.href;
}

/** The tab that shows the page, the one the user is looking at first. */
function tabOf(tabs: TabInfo[], pageUrl: string): TabInfo | undefined {
  const wanted = withoutFragment(pageUrl);
  const shown = tabs.filter((tab) => wanted !== undefined && withoutFragment(tab.url) === wanted);
  return shown.find((tab) => tab.active === true) ?? shown[0];
}

/** Scrolls the tab of the page to its end, posts the page again and returns the new resolution id and how the scroll stopped. */
export async function rescan(pageUrl: string, tools: RescanTools): Promise<Rescanned | undefined> {
  const tabId = tabOf(await tools.tabs().catch((): TabInfo[] => []), pageUrl)?.id;
  if (tabId === undefined) return undefined;
  const scanned = await tools.scroll(tabId).catch(() => undefined);
  if (scanned === undefined) return undefined;
  const made = await tools.call<{ id?: unknown }>("POST", "/resolutions", { links: [pageUrl], html: scanned.html }).catch(() => undefined);
  return typeof made?.id === "string" ? { id: made.id, stopped: scanned.stopped } : undefined;
}

function originOf(url: string | undefined): string | undefined {
  return url !== undefined && URL.canParse(url) ? new URL(url).origin : undefined;
}

/**
 * Answers a rescan request of a content script. Only a message sent from a page of the engine the
 * extension is connected to is served; any other gets an empty answer and nothing is done.
 * Returns false when the message is another one, true when the answer comes (later) through `respond`.
 */
export function answerRescan(
  message: unknown,
  senderUrl: string | undefined,
  engineOrigin: string | undefined,
  tools: RescanTools,
  respond: (answer: { id: string | undefined; stopped?: ScrollEnd }) => void,
): boolean {
  const row = message as { type?: unknown; pageUrl?: unknown } | null;
  if (row?.type !== RESCAN_COMMAND) return false;
  const trusted = engineOrigin !== undefined && originOf(senderUrl) === engineOrigin;
  if (!trusted || typeof row.pageUrl !== "string") {
    respond({ id: undefined });
    return true;
  }
  void rescan(row.pageUrl, tools).then((done) => respond(done ?? { id: undefined }));
  return true;
}
