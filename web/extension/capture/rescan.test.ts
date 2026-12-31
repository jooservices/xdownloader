import { afterEach, expect, test, vi } from "vitest";
import { RESCAN_COMMAND, SETTLE_MS, answerRescan, rescan, scrollToEnd, type RescanTools, type TabInfo } from "./rescan.ts";

const ENGINE = "http://127.0.0.1:17480";
const PAGE = "https://shop.example/list?page=1";

function tools(tabs: TabInfo[], html: string | null = "<html>after</html>", made: unknown = { id: "res_2" }) {
  const scroll = vi.fn(() => Promise.resolve(html ?? undefined));
  const call = vi.fn(() => Promise.resolve(made));
  const all: RescanTools = { tabs: () => Promise.resolve(tabs), scroll, call: call as never };
  return { all, scroll, call };
}

test("the tab of the page is scrolled and the page is posted again with its HTML", async () => {
  const { all, scroll, call } = tools([{ id: 1, url: "https://other.example/" }, { id: 7, url: PAGE }]);
  await expect(rescan(PAGE, all)).resolves.toBe("res_2");
  expect(scroll).toHaveBeenCalledWith(7);
  expect(call).toHaveBeenCalledWith("POST", "/resolutions", { links: [PAGE], html: "<html>after</html>" });
});

test("a fragment of the tab does not hide it, and the tab the user looks at wins", async () => {
  const { all, scroll } = tools([{ id: 3, url: `${PAGE}#a` }, { id: 4, url: `${PAGE}#b`, active: true }]);
  await rescan(PAGE, all);
  expect(scroll).toHaveBeenCalledWith(4);
});

test("a tab without a readable address, a broken page link or no tab at all does nothing", async () => {
  const none = tools([{ id: 1 }, { url: PAGE }]);
  await expect(rescan(PAGE, none.all)).resolves.toBeUndefined();
  await expect(rescan("not a link", tools([{ id: 1, url: "not a link" }]).all)).resolves.toBeUndefined();
  expect(none.scroll).not.toHaveBeenCalled();
  expect(none.call).not.toHaveBeenCalled();
});

test("a failed tab search, a failed scroll or an empty scroll sends nothing", async () => {
  const broken = tools([]);
  await expect(rescan(PAGE, { ...broken.all, tabs: () => Promise.reject(new Error("no tabs")) })).resolves.toBeUndefined();
  const refused = tools([{ id: 1, url: PAGE }]);
  await expect(rescan(PAGE, { ...refused.all, scroll: () => Promise.reject(new Error("no host permission")) })).resolves.toBeUndefined();
  const empty = tools([{ id: 1, url: PAGE }], null);
  await expect(rescan(PAGE, empty.all)).resolves.toBeUndefined();
  expect(empty.call).not.toHaveBeenCalled();
});

test("a refused post or an answer without an id gives no resolution", async () => {
  const { all } = tools([{ id: 1, url: PAGE }]);
  await expect(rescan(PAGE, { ...all, call: () => Promise.reject(new Error("html.too_large")) })).resolves.toBeUndefined();
  await expect(rescan(PAGE, tools([{ id: 1, url: PAGE }], "<p/>", { id: 5 }).all)).resolves.toBeUndefined();
  await expect(rescan(PAGE, tools([{ id: 1, url: PAGE }], "<p/>", null).all)).resolves.toBeUndefined();
});

test("a rescan message from a page of the engine is answered with the new resolution", async () => {
  const { all, call } = tools([{ id: 1, url: PAGE }]);
  const respond = vi.fn();
  expect(answerRescan({ type: RESCAN_COMMAND, pageUrl: PAGE }, `${ENGINE}/downloads/add/files?id=res_1`, ENGINE, all, respond)).toBe(true);
  await vi.waitFor(() => expect(respond).toHaveBeenCalledWith({ id: "res_2" }));
  expect(call).toHaveBeenCalledTimes(1);
});

test("a rescan message from a foreign page, with an unknown engine or without a link is answered empty and sends nothing (AC2)", () => {
  const { all, scroll, call } = tools([{ id: 1, url: PAGE }]);
  const respond = vi.fn();
  expect(answerRescan({ type: RESCAN_COMMAND, pageUrl: PAGE }, "https://evil.example/x", ENGINE, all, respond)).toBe(true);
  expect(answerRescan({ type: RESCAN_COMMAND, pageUrl: PAGE }, undefined, ENGINE, all, respond)).toBe(true);
  expect(answerRescan({ type: RESCAN_COMMAND, pageUrl: PAGE }, `${ENGINE}/`, undefined, all, respond)).toBe(true);
  expect(answerRescan({ type: RESCAN_COMMAND, pageUrl: 3 }, `${ENGINE}/`, ENGINE, all, respond)).toBe(true);
  expect(respond).toHaveBeenCalledTimes(4);
  expect(respond).toHaveBeenCalledWith({ id: undefined });
  expect(scroll).not.toHaveBeenCalled();
  expect(call).not.toHaveBeenCalled();
});

test("another message is not a rescan", () => {
  const respond = vi.fn();
  const { all } = tools([]);
  expect(answerRescan({ type: "x" }, `${ENGINE}/`, ENGINE, all, respond)).toBe(false);
  expect(answerRescan(null, `${ENGINE}/`, ENGINE, all, respond)).toBe(false);
  expect(respond).not.toHaveBeenCalled();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function fakePage(heights: number[]) {
  let step = 0;
  const scrolled: number[] = [];
  vi.stubGlobal("window", { scrollY: 40, scrollTo: (to: { top: number }) => { scrolled.push(to.top); step += 1; } });
  vi.stubGlobal("document", {
    documentElement: {
      get scrollHeight() { return heights[Math.min(step, heights.length - 1)]; },
      outerHTML: "<html>end</html>",
    },
  });
  return scrolled;
}

test("scrollToEnd scrolls until the height stops growing, however long that takes, and puts the page back", async () => {
  vi.useFakeTimers();
  const scrolled = fakePage([100, 200, 300, 300]);
  const done = scrollToEnd(SETTLE_MS);
  await vi.advanceTimersByTimeAsync(SETTLE_MS * 1000);
  await expect(done).resolves.toBe("<html>end</html>");
  expect(scrolled).toEqual([100, 200, 300, 40]);
});

test("scrollToEnd of a page that does not grow scrolls once", async () => {
  vi.useFakeTimers();
  const scrolled = fakePage([500]);
  const done = scrollToEnd(5);
  await vi.advanceTimersByTimeAsync(5);
  await done;
  expect(scrolled).toEqual([500, 40]);
});
