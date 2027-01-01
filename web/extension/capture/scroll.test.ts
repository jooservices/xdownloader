import { afterEach, expect, test, vi } from "vitest";
import { QUIET_MS, SCROLL_LIMIT, pageHtml, scrollToEnd } from "./scroll.ts";

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

/**
 * A page of 1700 px in a window of 500 px. `grows(bottom)` says how much height the page adds after the
 * step-th scroll to the bottom, `after` ms later; every change is announced to the observers.
 */
function fakePage(grows: (step: number) => number, after = 100) {
  const watchers = new Set<() => void>();
  let height = 1700;
  let top = 40;
  let bottoms = 0;
  const scrolls: number[] = [];
  const announce = () => watchers.forEach((watcher) => watcher());
  vi.stubGlobal("MutationObserver", class {
    constructor(private readonly watcher: () => void) {}
    observe() { watchers.add(this.watcher); }
    disconnect() { watchers.delete(this.watcher); }
  });
  vi.stubGlobal("window", {
    innerHeight: 500,
    get scrollY() { return top; },
    scrollBy: (to: { top: number }) => {
      top = Math.min(top + to.top, height - 500);
      scrolls.push(top);
      if (top < height - 500) return;
      bottoms += 1;
      const added = grows(bottoms);
      if (added > 0) setTimeout(() => { height += added; announce(); }, after);
    },
    scrollTo: (to: { top: number }) => { top = to.top; scrolls.push(top); },
  });
  vi.stubGlobal("document", { documentElement: { get scrollHeight() { return height; }, outerHTML: "<html>end</html>" } });
  return { scrolls, heightNow: () => height };
}

test("the constants are the ones of the ticket", () => {
  expect(QUIET_MS).toBe(800);
  expect(SCROLL_LIMIT).toEqual({ steps: 50, ms: 60_000 });
});

test("the page scrolls one page at a time up to the bottom and returns end when nothing new comes", async () => {
  vi.useFakeTimers();
  const page = fakePage(() => 0);
  const done = scrollToEnd(SCROLL_LIMIT);
  await vi.advanceTimersByTimeAsync(60_000);
  await expect(done).resolves.toBe("end");
  // 40 -> 540 -> 1040 -> 1200 (the bottom: 1700 - 500), then the page is put back where it was.
  expect(page.scrolls).toEqual([540, 1040, 1200, 40]);
});

test("a page that adds content five times is followed until it stops (AC1)", async () => {
  vi.useFakeTimers();
  const page = fakePage((bottom) => (bottom <= 5 ? 1000 : 0));
  const done = scrollToEnd(SCROLL_LIMIT);
  await vi.advanceTimersByTimeAsync(60_000);
  await expect(done).resolves.toBe("end");
  expect(page.heightNow()).toBe(6700);
});

test("a page that never ends stops after 50 steps and returns limit (AC2)", async () => {
  vi.useFakeTimers();
  const page = fakePage(() => 2000);
  const done = scrollToEnd(SCROLL_LIMIT);
  await vi.advanceTimersByTimeAsync(60_000);
  await expect(done).resolves.toBe("limit");
  expect(page.scrolls.length).toBe(51); // 50 steps and the move back
  expect(page.scrolls.at(-1)).toBe(40);
});

test("the time limit stops the scan even before the steps are used up", async () => {
  vi.useFakeTimers();
  fakePage(() => 2000);
  const done = scrollToEnd({ steps: 50, ms: 3000 });
  await vi.advanceTimersByTimeAsync(10_000);
  await expect(done).resolves.toBe("limit");
});

test("a page that changes all the time cannot hold a step longer than the time limit", async () => {
  vi.useFakeTimers();
  const page = fakePage(() => 0);
  const ticker = setInterval(() => (globalThis.document as unknown as { documentElement: unknown }) && undefined, 1);
  const watchers = vi.fn();
  vi.stubGlobal("MutationObserver", class {
    constructor(private readonly watcher: () => void) {}
    observe() { setInterval(this.watcher, 100); watchers(); }
    disconnect() { return undefined; }
  });
  const done = scrollToEnd({ steps: 50, ms: 2000 });
  await vi.advanceTimersByTimeAsync(5000);
  clearInterval(ticker);
  await expect(done).resolves.toBe("limit");
  expect(page.scrolls.at(-1)).toBe(40);
});

test("the quiet window waits for 800 ms after the last change", async () => {
  vi.useFakeTimers();
  const page = fakePage(() => 0);
  const done = scrollToEnd(SCROLL_LIMIT);
  await vi.advanceTimersByTimeAsync(QUIET_MS - 1);
  expect(page.scrolls).toEqual([540]);
  await vi.advanceTimersByTimeAsync(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(page.scrolls).toEqual([540, 1040]);
  await vi.advanceTimersByTimeAsync(60_000);
  await done;
});

test("the default quiet window is the constant", async () => {
  vi.useFakeTimers();
  const page = fakePage(() => 0);
  void scrollToEnd({ steps: 1, ms: 60_000 }, QUIET_MS);
  await vi.advanceTimersByTimeAsync(QUIET_MS);
  expect(page.scrolls.at(-1)).toBe(40);
  expect(scrollToEnd.toString()).toContain(`quietMs = ${String(QUIET_MS)}`);
});

test("pageHtml returns the HTML of the page", () => {
  fakePage(() => 0);
  expect(pageHtml()).toBe("<html>end</html>");
});
