import { VERIFY_COMMAND } from "./challenge.ts";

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
}

/** The id of the download that a page message asks to verify, or null for any other message. */
export function verifyRequest(data: unknown): string | null {
  const row = data as { channel?: unknown; type?: unknown; downloadId?: unknown } | null;
  if (row?.channel !== PAGE_CHANNEL || row.type !== VERIFY_COMMAND) return null;
  return typeof row.downloadId === "string" ? row.downloadId : null;
}

/**
 * Passes a "Mở để xác minh" press of the Web page on to the background and acknowledges it, so the
 * page knows an extension is connected. Without this script in the page the page gets no answer.
 */
export function relayVerify(env: RelayEnv): void {
  env.page.addEventListener("message", (event) => {
    const id = event.source === env.page ? verifyRequest(event.data) : null;
    if (id === null) return;
    env.send({ type: VERIFY_COMMAND, downloadId: id });
    env.page.postMessage({ channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: id }, env.page.location.origin);
  });
}
