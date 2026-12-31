// The page talks to the extension of the same browser through `window.postMessage`. The extension's
// content script (web/extension/capture/relay.ts) hands the request to its background and answers
// with an acknowledgement. No answer in time means no extension is connected in this browser.
// The strings are repeated there because the extension may not use this package.

/** Marks a message that the page sends to the extension. */
export const PAGE_CHANNEL = "xdownloader-page";
/** Marks a message that the extension answers with. */
export const EXTENSION_CHANNEL = "xdownloader-extension";
/** The command of the extension that opens the check page of a held download. */
export const VERIFY_COMMAND = "verify-human-check";
/** How long the page waits for the extension to answer. */
export const ANSWER_MS = 1500;

/** `opened`: the extension took the request; `no_extension`: nobody answered. */
export type Asked = "opened" | "no_extension";

function isAnswer(data: unknown, id: string): boolean {
  const row = data as { channel?: unknown; type?: unknown; downloadId?: unknown } | null;
  return row?.channel === EXTENSION_CHANNEL && row.type === VERIFY_COMMAND && row.downloadId === id;
}

/** Asks the extension to open the check page of a held download, and tells whether it answered. */
export function askToVerify(id: string, wait: number = ANSWER_MS): Promise<Asked> {
  return new Promise<Asked>((resolve) => {
    const finish = (result: Asked): void => {
      window.clearTimeout(timer);
      window.removeEventListener("message", listen);
      resolve(result);
    };
    const listen = (event: MessageEvent): void => {
      if (event.source === window && isAnswer(event.data, id)) finish("opened");
    };
    const timer = window.setTimeout(() => finish("no_extension"), wait);
    window.addEventListener("message", listen);
    window.postMessage({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: id }, window.location.origin);
  });
}
