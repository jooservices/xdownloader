/** The command of the page (V24) that asks the extension to scroll a page to its end and scan it again. */
export const RESCAN_COMMAND = "rescan-resolution";
/** How long the page may stay still after a scroll before it counts as having stopped growing. */
export const SETTLE_MS = 1000;

/** The part of a browser tab that the search of a page needs. */
export interface TabInfo {
  id?: number | undefined;
  url?: string | undefined;
  active?: boolean | undefined;
}

/** What the rescan needs of the browser and of the engine. */
export interface RescanTools {
  tabs(): Promise<TabInfo[]>;
  /** Scrolls the tab until its height stops growing and returns its HTML, or undefined when it cannot. */
  scroll(tabId: number): Promise<string | undefined>;
  call<T>(method: string, path: string, body?: unknown): Promise<T>;
}

/**
 * Runs inside the page (the browser injects this function, so it uses nothing outside itself).
 * Scrolls to the bottom again and again until the height of the page stops growing, with no time
 * limit, puts the page back where the user left it and returns the HTML as it is now.
 */
export async function scrollToEnd(settleMs: number): Promise<string> {
  const start = window.scrollY;
  let height = -1;
  while (document.documentElement.scrollHeight !== height) {
    height = document.documentElement.scrollHeight;
    window.scrollTo({ top: height, behavior: "instant" });
    await new Promise<void>((done) => {
      setTimeout(done, settleMs);
    });
  }
  window.scrollTo({ top: start, behavior: "instant" });
  return document.documentElement.outerHTML;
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

/** Scrolls the tab of the page to its end, posts the page again and returns the new resolution id. */
export async function rescan(pageUrl: string, tools: RescanTools): Promise<string | undefined> {
  const tabId = tabOf(await tools.tabs().catch((): TabInfo[] => []), pageUrl)?.id;
  if (tabId === undefined) return undefined;
  const html = await tools.scroll(tabId).catch(() => undefined);
  if (html === undefined) return undefined;
  const made = await tools.call<{ id?: unknown }>("POST", "/resolutions", { links: [pageUrl], html }).catch(() => undefined);
  return typeof made?.id === "string" ? made.id : undefined;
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
  respond: (answer: { id: string | undefined }) => void,
): boolean {
  const row = message as { type?: unknown; pageUrl?: unknown } | null;
  if (row?.type !== RESCAN_COMMAND) return false;
  const trusted = engineOrigin !== undefined && originOf(senderUrl) === engineOrigin;
  if (!trusted || typeof row.pageUrl !== "string") {
    respond({ id: undefined });
    return true;
  }
  void rescan(row.pageUrl, tools).then((id) => respond({ id }));
  return true;
}
