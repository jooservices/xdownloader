// V24 asks the extension of the same browser to scroll the page of a resolution to its end and scan it
// again. The request goes through `window.postMessage` like the one of verify.ts; the content script
// (web/extension/capture/relay.ts) serves it only on the engine's own page and opens V24 on the new
// resolution when it is ready. The strings are repeated there because the extension may not use this package.

import { PAGE_CHANNEL } from "./verify.ts";

/** The command of the extension that scrolls a page to its end and scans it again. */
export const RESCAN_COMMAND = "rescan-resolution";

/** Asks the extension to scan the page again; no extension in this browser means nobody hears it. */
export function askToRescan(pageUrl: string): void {
  window.postMessage({ channel: PAGE_CHANNEL, type: RESCAN_COMMAND, pageUrl }, window.location.origin);
}
