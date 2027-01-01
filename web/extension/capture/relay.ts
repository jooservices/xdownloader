import { VERIFY_COMMAND } from "./challenge.ts";
import { RESCAN_COMMAND, type Rescanned } from "./rescan.ts";
import type { ScrollEnd } from "./scroll.ts";

/** Marks a message that the Web page sends to the extension (the same string as web/data/verify.ts). */
export const PAGE_CHANNEL = "xdownloader-page";
/** Marks the answer of the extension to the page. */
export const EXTENSION_CHANNEL = "xdownloader-extension";

/** What the content script needs of its page and of the extension. */
export interface RelayEnv {
  /** The window of the page; only its own messages are taken. */
  page: Pick<Window, "addEventListener" | "postMessage" | "location">;
  /** Hands the command to the background of the extension. */
  send(message: { type: string; downloadId: string }): void;
  /** The origin of the engine the extension is connected to, or undefined when it is not known. */
  engineOrigin(): Promise<string | undefined>;
}

/** The question of the content script to the background: which engine origin do you know? */
export const ENGINE_ORIGIN_QUERY = "engine-origin";

/** Answers the engine origin question of a content script; false when the message is another one. */
export function answerEngineOrigin(
  message: unknown,
  engineOrigin: () => string | undefined,
  respond: (answer: { origin: string | undefined }) => void,
): boolean {
  if ((message as { type?: unknown } | null)?.type !== ENGINE_ORIGIN_QUERY) return false;
  respond({ origin: engineOrigin() });
  return true;
}

/** Asks the background for the engine origin; a failed or malformed answer means unknown. */
export async function askEngineOrigin(ask: (message: { type: string }) => Promise<unknown>): Promise<string | undefined> {
  const answer = (await ask({ type: ENGINE_ORIGIN_QUERY }).catch(() => undefined)) as { origin?: unknown } | undefined;
  return typeof answer?.origin === "string" ? answer.origin : undefined;
}

/** The id of the download that a page message asks to verify, or null for any other message. */
export function verifyRequest(data: unknown): string | null {
  const row = data as { channel?: unknown; type?: unknown; downloadId?: unknown } | null;
  if (row?.channel !== PAGE_CHANNEL || row.type !== VERIFY_COMMAND) return null;
  return typeof row.downloadId === "string" ? row.downloadId : null;
}

/** Calls `serve` with the request of a page message, but only when the page is the engine's own page. */
function serveEnginePage<T>(env: Pick<RelayEnv, "page" | "engineOrigin">, parse: (data: unknown) => T | null, serve: (request: T, origin: string) => void): void {
  env.page.addEventListener("message", (event) => {
    const request = event.source === env.page ? parse(event.data) : null;
    if (request === null) return;
    void env.engineOrigin().then((engine) => {
      const origin = env.page.location.origin;
      if (engine === undefined || origin !== engine) return;
      serve(request, origin);
    });
  });
}

/**
 * Passes a "Mở để xác minh" press of the Web page on to the background and acknowledges it, so the
 * page knows an extension is connected. Only the page of the engine the extension is connected to
 * is served; any other page gets no answer and nothing is sent, so it cannot even detect the extension.
 */
export function relayVerify(env: RelayEnv): void {
  serveEnginePage(env, verifyRequest, (id, origin) => {
    env.send({ type: VERIFY_COMMAND, downloadId: id });
    env.page.postMessage({ channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: id }, origin);
  });
}

/** What the content script needs to serve a rescan request of V24. */
export interface RescanEnv extends Pick<RelayEnv, "page" | "engineOrigin"> {
  /** Asks the background to scroll the tab of the page and scan it again; the new resolution id, or undefined. */
  rescan(pageUrl: string): Promise<Rescanned | undefined>;
}

/** The page link of a rescan request of the Web page, or null for any other message. */
export function rescanRequest(data: unknown): string | null {
  const row = data as { channel?: unknown; type?: unknown; pageUrl?: unknown } | null;
  if (row?.channel !== PAGE_CHANNEL || row.type !== RESCAN_COMMAND) return null;
  return typeof row.pageUrl === "string" ? row.pageUrl : null;
}

/** The query parameter that tells V24 the scroll stopped at its limit (V24 shows the notice once and removes it). */
export const STOPPED_QUERY = "stopped";

/** The address of V24 that shows another resolution: the same page, with the new id (and the limit notice when it applies). */
export function showResolution(current: string, id: string, stopped: ScrollEnd = "end"): string {
  const next = new URL(current);
  next.searchParams.set("id", id);
  if (stopped === "limit") next.searchParams.set(STOPPED_QUERY, "limit");
  else next.searchParams.delete(STOPPED_QUERY);
  return next.href;
}

/**
 * Passes the "Quét lại, cuộn hết trang" press of V24 on to the background, and when the page has
 * been scanned again opens V24 on the new resolution. Same rule as relayVerify: only the engine's own page.
 */
export function relayRescan(env: RescanEnv): void {
  serveEnginePage(env, rescanRequest, (pageUrl) => {
    void env.rescan(pageUrl).then((done) => {
      if (done !== undefined) env.page.location.assign(showResolution(env.page.location.href, done.id, done.stopped));
    });
  });
}
