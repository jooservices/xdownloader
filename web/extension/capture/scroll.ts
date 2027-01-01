/** How the scan stopped: at the end of the page, or because a limit was reached first. */
export type ScrollEnd = "end" | "limit";

/** The quiet window after a scroll: nothing new may arrive for this long before the next step. */
export const QUIET_MS = 800;
/** The limits of one scan: at most 50 steps and 60 seconds. */
export const SCROLL_LIMIT = { steps: 50, ms: 60_000 } as const;

/**
 * Runs inside the page (the browser injects this function, so it uses nothing outside itself; the
 * default of `quietMs` is therefore a literal that the test keeps equal to QUIET_MS).
 * Scrolls one page at a time and after each step waits until nothing new has arrived for `quietMs`.
 * Stops at the end of the page ("end": the last step brought nothing new and the bottom is reached) or
 * when `limit.steps` or `limit.ms` is used up ("limit"). Puts the page back where the user left it.
 */
export async function scrollToEnd(limit: { steps: number; ms: number }, quietMs: number = 800): Promise<ScrollEnd> {
  const start = window.scrollY;
  const deadline = Date.now() + limit.ms;
  const height = (): number => document.documentElement.scrollHeight;
  const settle = (): Promise<void> =>
    new Promise<void>((done) => {
      const watch = new MutationObserver(() => {
        clearTimeout(quiet);
        quiet = setTimeout(finish, quietMs);
      });
      const cap = setTimeout(() => finish(), Math.max(0, deadline - Date.now()));
      let quiet = setTimeout(() => finish(), quietMs);
      function finish(): void {
        clearTimeout(quiet);
        clearTimeout(cap);
        watch.disconnect();
        done();
      }
      watch.observe(document, { childList: true, subtree: true, attributes: true, characterData: true });
    });
  let stopped: ScrollEnd = "limit";
  for (let step = 0; step < limit.steps && Date.now() < deadline; step += 1) {
    const before = height();
    window.scrollBy({ top: window.innerHeight, behavior: "instant" });
    await settle();
    if (height() === before && window.scrollY + window.innerHeight >= height() - 1) {
      stopped = "end";
      break;
    }
  }
  window.scrollTo({ top: start, behavior: "instant" });
  return stopped;
}

/** Runs inside the page like scrollToEnd: the HTML of the page as it is now. */
export function pageHtml(): string {
  return document.documentElement.outerHTML;
}
