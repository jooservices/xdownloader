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

/**
 * Passes a "Mở để xác minh" press of the Web page on to the background and acknowledges it, so the
 * page knows an extension is connected. Only the page of the engine the extension is connected to
 * is served; any other page gets no answer and nothing is sent, so it cannot even detect the extension.
 */
export function relayVerify(env: RelayEnv): void {
  env.page.addEventListener("message", (event) => {
    const id = event.source === env.page ? verifyRequest(event.data) : null;
    if (id === null) return;
    void env.engineOrigin().then((engine) => {
      const origin = env.page.location.origin;
      if (engine === undefined || origin !== engine) return;
      env.send({ type: VERIFY_COMMAND, downloadId: id });
      env.page.postMessage({ channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: id }, origin);
    });
  });
}
