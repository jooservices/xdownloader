// @vitest-environment happy-dom
import { afterEach, expect, test, vi } from "vitest";
import {
  MENU_TITLES,
  NOTHING_TO_DOWNLOAD,
  NO_IMAGES_ON_PAGE,
  NO_LINKS_IN_SELECTION,
  NO_TABS_PERMISSION,
  PAGE_QUERY,
  SEND_FAILED,
  NOTICE_COMMAND,
  answerMenuMessage,
  answerPageQuery,
  linksIn,
  menus,
  registerMenus,
  runMenu,
  showNotice,
  uniqueLinks,
  viewOfResolution,
  type MenuTools,
} from "./menus.ts";

const ENGINE = "http://127.0.0.1:17480";
const PAGE = "https://shop.example/list";

afterEach(() => {
  document.body.innerHTML = "";
});

function selectAll(html: string): Range {
  document.body.innerHTML = html;
  const range = document.createRange();
  range.selectNodeContents(document.body);
  return range;
}

test("the menu has one entry per kind, with the labels of the ticket", () => {
  expect(menus).toEqual(["link", "image", "selection", "page", "images", "tabs"]);
  expect(menus.map((kind) => MENU_TITLES[kind])).toEqual([
    "Tải link này",
    "Tải ảnh này",
    "Tải link trong phần chọn",
    "Tải mọi link trên trang",
    "Tải mọi ảnh trên trang",
    "Tải link từ mọi tab",
  ]);
});

test("AC1: 12 links of which one appears twice are 11 different ones", () => {
  const anchors = Array.from({ length: 11 }, (_, i) => `<a href="https://files.example/f${String(i)}.zip">f${String(i)}</a>`);
  const range = selectAll(`<p>${anchors.join(" ")} <a href="https://files.example/f3.zip">again</a></p>`);
  const found = linksIn(range);
  expect(found).toHaveLength(11);
  expect(found[0]).toBe("https://files.example/f0.zip");
});

test("links that are only written as text are found, relative links use the page, other schemes are left out", () => {
  const range = selectAll(
    '<p>see https://a.example/x.iso, and (http://b.example/y?q=1). <a href="/rel.zip">r</a> <a href="mailto:me@x.example">m</a> <a href="javascript:void(0)">j</a> <a>none</a></p>',
  );
  expect(linksIn(range)).toEqual([`${window.location.origin}/rel.zip`, "https://a.example/x.iso", "http://b.example/y?q=1"]);
});

test("only the anchors inside the range count, also when the range starts inside an anchor", () => {
  document.body.innerHTML = '<a id="a" href="https://a.example/1">one</a><a id="b" href="https://b.example/2">two</a><a id="c" href="https://c.example/3">three</a>';
  const inside = document.createRange();
  inside.setStart(document.getElementById("a")!.firstChild!, 1);
  inside.setEnd(document.getElementById("b")!.firstChild!, 1);
  expect(linksIn(inside)).toEqual(["https://a.example/1", "https://b.example/2"]);
  const single = document.createRange();
  single.setStart(document.getElementById("c")!.firstChild!, 1);
  single.setEnd(document.getElementById("c")!.firstChild!, 3);
  expect(linksIn(single)).toEqual(["https://c.example/3"]);
});

test("a range without a link has no links", () => {
  expect(linksIn(selectAll("<p>nothing to see</p>"))).toEqual([]);
});

test("uniqueLinks keeps the first of equal addresses, drops what is not http(s) and what is broken", () => {
  expect(uniqueLinks(["http://a.example", "http://a.example/", "ftp://a.example/f", "not a link", "https://b.example/#x", "https://b.example/#y"])).toEqual([
    "http://a.example/",
    "https://b.example/#x",
    "https://b.example/#y",
  ]);
});

test("a page query answers the selection links or the HTML, and nothing for another message", () => {
  selectAll('<a href="https://a.example/1">x</a>');
  const selection = window.getSelection()!;
  selection.removeAllRanges();
  selection.addRange(selectAll('<a href="https://a.example/1">x</a> <a href="https://a.example/1">y</a> https://t.example/z'));
  expect(answerPageQuery({ type: PAGE_QUERY, what: "selection" }, document)).toEqual({ links: ["https://a.example/1", "https://t.example/z"] });
  selection.removeAllRanges();
  expect(answerPageQuery({ type: PAGE_QUERY, what: "selection" }, document)).toEqual({ links: [] });
  expect(answerPageQuery({ type: PAGE_QUERY, what: "html" }, document)).toEqual({ html: document.documentElement.outerHTML });
  expect(answerPageQuery({ type: PAGE_QUERY, what: "other" }, document)).toBeUndefined();
  expect(answerPageQuery({ type: PAGE_QUERY, what: "selection" }, { getSelection: () => null } as unknown as Document)).toEqual({ links: [] });
  expect(answerPageQuery({ type: "x" }, document)).toBeUndefined();
  expect(answerPageQuery(null, document)).toBeUndefined();
});

test("a notice is shown as a status in the page and replaces the one before", () => {
  vi.useFakeTimers();
  showNotice(document, "Một");
  showNotice(document, NO_LINKS_IN_SELECTION);
  const shown = document.querySelectorAll("[data-xdownloader-notice]");
  expect(shown).toHaveLength(1);
  expect(shown[0]?.getAttribute("role")).toBe("status");
  expect(shown[0]?.textContent).toBe("Không có link nào trong phần chọn");
  vi.runAllTimers();
  expect(document.querySelectorAll("[data-xdownloader-notice]")).toHaveLength(0);
  vi.useRealTimers();
});

test("the address of V24 is the add page of the engine with the id of the resolution", () => {
  expect(viewOfResolution("res_1", ENGINE)).toBe(`${ENGINE}/downloads/add/files?id=res_1`);
  expect(viewOfResolution("res a", undefined)).toBe("http://127.0.0.1:17480/downloads/add/files?id=res%20a");
});

interface Setup {
  tools: MenuTools;
  call: ReturnType<typeof vi.fn>;
  open: ReturnType<typeof vi.fn>;
  tell: ReturnType<typeof vi.fn>;
  create: ReturnType<typeof vi.fn>;
  request: ReturnType<typeof vi.fn>;
  askPage: ReturnType<typeof vi.fn>;
  headers: ReturnType<typeof vi.fn>;
  log: ReturnType<typeof vi.fn>;
}

function setup(
  options: {
    granted?: string[];
    requestAnswer?: boolean;
    page?: (query: { what: string }) => unknown;
    tabs?: Array<{ id?: number; url?: string; incognito?: boolean }>;
    call?: (method: string, path: string, body?: unknown) => Promise<unknown>;
    origin?: string | undefined;
    withLog?: boolean;
  } = {},
): Setup {
  const granted = options.granted ?? ["contextMenus", "tabs"];
  const call = vi.fn(options.call ?? (() => Promise.resolve({ id: "res_9" })));
  const open = vi.fn();
  const tell = vi.fn(() => Promise.resolve());
  const create = vi.fn();
  const request = vi.fn(() => Promise.resolve(options.requestAnswer ?? false));
  const askPage = vi.fn((_tab: number, query: { what: string }) => {
    if (options.page === undefined) return Promise.reject(new Error("no content script"));
    return Promise.resolve(options.page(query));
  });
  const headers = vi.fn(() => Promise.resolve([{ name: "Referer", value: PAGE }]));
  const log = vi.fn();
  const tools: MenuTools = {
    has: (permission) => Promise.resolve(granted.includes(permission)),
    request: request as never,
    create: create as never,
    tabs: () => Promise.resolve(options.tabs ?? []),
    askPage: askPage as never,
    tell: tell as never,
    call: call as never,
    headers: headers as never,
    open: open as never,
    engineOrigin: () => ("origin" in options ? options.origin : ENGINE),
    ...(options.withLog === false ? {} : { log }),
  };
  return { tools, call, open, tell, create, request, askPage, headers, log };
}

const TAB = { id: 5, url: PAGE, incognito: false };

test("the entries are made only while the browser allows the menu", async () => {
  const ok = setup();
  await expect(registerMenus(ok.tools)).resolves.toBe(true);
  expect(ok.create.mock.calls.map((row) => (row[0] as { id: string }).id)).toEqual(["link", "image", "selection", "page", "images", "tabs"]);
  expect(ok.create.mock.calls[0]?.[0]).toEqual({ id: "link", title: "Tải link này", contexts: ["link"] });
  expect(ok.create.mock.calls[4]?.[0]).toEqual({ id: "images", title: "Tải mọi ảnh trên trang", contexts: ["all"] });
  const none = setup({ granted: ["tabs"] });
  await expect(registerMenus(none.tools)).resolves.toBe(false);
  expect(none.create).not.toHaveBeenCalled();
});

test("a link and an image go to POST /resolutions with the headers of the page, and V24 opens", async () => {
  const one = setup();
  await runMenu("link", { linkUrl: "https://f.example/a.zip", pageUrl: PAGE }, TAB, one.tools);
  expect(one.headers).toHaveBeenCalledWith({ url: "https://f.example/a.zip", finalUrl: "", referrer: PAGE, incognito: false });
  expect(one.call).toHaveBeenCalledWith("POST", "/resolutions", { links: ["https://f.example/a.zip"], headers: [{ name: "Referer", value: PAGE }] });
  expect(one.open).toHaveBeenCalledWith(`${ENGINE}/downloads/add/files?id=res_9`);
  const image = setup();
  await runMenu("image", { srcUrl: "https://f.example/p.png" }, { id: 5, incognito: true }, image.tools);
  expect(image.headers).toHaveBeenCalledWith({ url: "https://f.example/p.png", finalUrl: "", referrer: "", incognito: true });
  expect(image.call).toHaveBeenCalledWith("POST", "/resolutions", expect.objectContaining({ links: ["https://f.example/p.png"] }));
});

test("a link without headers sends none, and a broken link says there is nothing", async () => {
  const bare = setup();
  bare.headers.mockResolvedValueOnce([]);
  await runMenu("link", { linkUrl: "https://f.example/a.zip" }, TAB, bare.tools);
  expect(bare.call).toHaveBeenCalledWith("POST", "/resolutions", { links: ["https://f.example/a.zip"] });
  const broken = setup();
  await runMenu("link", { linkUrl: "javascript:alert(1)" }, TAB, broken.tools);
  await runMenu("image", {}, TAB, broken.tools);
  expect(broken.call).not.toHaveBeenCalled();
  expect(broken.tell).toHaveBeenCalledWith(5, NOTHING_TO_DOWNLOAD);
});

test("AC1: a selection of 12 links with one twice shows 11 in V24", async () => {
  const found = Array.from({ length: 12 }, (_, i) => `https://files.example/f${String(i % 11)}.zip`);
  const s = setup({ page: () => ({ links: found }) });
  await runMenu("selection", { selectionText: "x" }, TAB, s.tools);
  const body = s.call.mock.calls[0]?.[2] as { links: string[]; headers?: unknown };
  expect(body.links).toHaveLength(11);
  expect(body.headers).toBeUndefined();
  expect(s.headers).not.toHaveBeenCalled();
  expect(s.open).toHaveBeenCalledWith(`${ENGINE}/downloads/add/files?id=res_9`);
});

test("AC2: a selection without links says so and sends nothing", async () => {
  const s = setup({ page: () => ({ links: [] }) });
  await runMenu("selection", { selectionText: "no links here" }, TAB, s.tools);
  expect(s.tell).toHaveBeenCalledWith(5, "Không có link nào trong phần chọn");
  expect(s.call).not.toHaveBeenCalled();
  expect(s.open).not.toHaveBeenCalled();
});

test("a selection in a tab without a content script is read from its text", async () => {
  const s = setup();
  await runMenu("selection", { selectionText: "get https://t.example/one and https://t.example/one and http://u.example/two" }, TAB, s.tools);
  expect(s.call).toHaveBeenCalledWith("POST", "/resolutions", { links: ["https://t.example/one", "http://u.example/two"] });
  const other = setup({ page: () => ({ nope: true }) });
  await runMenu("selection", {}, TAB, other.tools);
  expect(other.tell).toHaveBeenCalledWith(5, NO_LINKS_IN_SELECTION);
  const noTab = setup();
  await runMenu("selection", { selectionText: "https://t.example/x" }, {}, noTab.tools);
  expect(noTab.askPage).not.toHaveBeenCalled();
  expect(noTab.call).toHaveBeenCalledTimes(1);
});

test("the page is sent as the browser has it, or as its address when the tab cannot be read", async () => {
  const s = setup({ page: () => ({ html: "<html>page</html>" }) });
  await runMenu("page", { pageUrl: PAGE }, TAB, s.tools);
  expect(s.call).toHaveBeenCalledWith("POST", "/resolutions", { links: [PAGE], html: "<html>page</html>" });
  const blind = setup();
  await runMenu("page", {}, TAB, blind.tools);
  expect(blind.call).toHaveBeenCalledWith("POST", "/resolutions", { links: [PAGE] });
  const empty = setup({ page: () => ({}) });
  await runMenu("page", { pageUrl: PAGE }, TAB, empty.tools);
  expect(empty.call).toHaveBeenCalledWith("POST", "/resolutions", { links: [PAGE] });
  const none = setup();
  await runMenu("page", {}, { id: 5, url: "chrome://extensions" }, none.tools);
  await runMenu("page", {}, { id: 5 }, none.tools);
  expect(none.tell).toHaveBeenCalledTimes(2);
  expect(none.call).not.toHaveBeenCalled();
});

test("the links of all tabs go as they are, each once, without private windows and without other schemes", async () => {
  const tabs = [
    { id: 1, url: "https://a.example/" },
    { id: 2, url: "https://a.example/" },
    { id: 3, url: "https://b.example/x", incognito: false },
    { id: 4, url: "https://secret.example/", incognito: true },
    { id: 6, url: "chrome://settings" },
    { id: 7 },
  ];
  const s = setup({ tabs });
  await runMenu("tabs", {}, TAB, s.tools);
  expect(s.call).toHaveBeenCalledWith("POST", "/resolutions", { links: ["https://a.example/", "https://b.example/x"] });
  expect(s.request).not.toHaveBeenCalled();
  const inPrivate = setup({ tabs });
  await runMenu("tabs", {}, { id: 5, incognito: true }, inPrivate.tools);
  expect(inPrivate.call).toHaveBeenCalledWith("POST", "/resolutions", { links: ["https://secret.example/"] });
});

test("without the tabs permission it is asked for once, and a refusal says why", async () => {
  const tabs = [{ id: 1, url: "https://a.example/" }];
  const asked = setup({ granted: ["contextMenus"], requestAnswer: true, tabs });
  await runMenu("tabs", {}, TAB, asked.tools);
  expect(asked.request).toHaveBeenCalledWith("tabs");
  expect(asked.call).toHaveBeenCalledTimes(1);
  const refused = setup({ granted: ["contextMenus"], requestAnswer: false, tabs });
  await runMenu("tabs", {}, TAB, refused.tools);
  expect(refused.tell).toHaveBeenCalledWith(5, NO_TABS_PERMISSION);
  expect(refused.call).not.toHaveBeenCalled();
});

test("no open tab with a link says there is nothing, a tab search that fails too", async () => {
  const s = setup({ tabs: [{ id: 1, url: "about:blank" }] });
  await runMenu("tabs", {}, TAB, s.tools);
  expect(s.tell).toHaveBeenCalledWith(5, NOTHING_TO_DOWNLOAD);
  const broken = setup();
  broken.tools.tabs = () => Promise.reject(new Error("no tabs"));
  await runMenu("tabs", {}, TAB, broken.tools);
  expect(broken.tell).toHaveBeenCalledWith(5, NOTHING_TO_DOWNLOAD);
});

test("a refused or unanswered post says it failed and opens nothing; the engine origin falls back to the usual one", async () => {
  const refused = setup({ call: () => Promise.reject(new Error("link.invalid")) });
  await runMenu("link", { linkUrl: "https://f.example/a.zip" }, TAB, refused.tools);
  expect(refused.tell).toHaveBeenCalledWith(5, SEND_FAILED);
  expect(refused.open).not.toHaveBeenCalled();
  const noId = setup({ call: () => Promise.resolve({ id: 3 }) });
  await runMenu("link", { linkUrl: "https://f.example/a.zip" }, TAB, noId.tools);
  expect(noId.tell).toHaveBeenCalledWith(5, SEND_FAILED);
  const unknown = setup({ origin: undefined });
  await runMenu("link", { linkUrl: "https://f.example/a.zip" }, TAB, unknown.tools);
  expect(unknown.open).toHaveBeenCalledWith("http://127.0.0.1:17480/downloads/add/files?id=res_9");
});

test("a notice for a tab that cannot show it does not stop the menu", async () => {
  const s = setup();
  s.tell.mockRejectedValue(new Error("no content script"));
  await expect(runMenu("link", {}, TAB, s.tools)).resolves.toBeUndefined();
  await expect(runMenu("link", {}, {}, s.tools)).resolves.toBeUndefined();
});

test("the content script shows a notice, answers a page query, and leaves another message alone", () => {
  const respond = vi.fn();
  answerMenuMessage({ type: NOTICE_COMMAND, text: "Xin chào" }, document, respond);
  expect(document.querySelector("[data-xdownloader-notice]")?.textContent).toBe("Xin chào");
  expect(respond).toHaveBeenCalledWith({});
  answerMenuMessage({ type: PAGE_QUERY, what: "html" }, document, respond);
  expect(respond).toHaveBeenLastCalledWith({ html: document.documentElement.outerHTML });
  document.title = "Gallery";
  document.body.innerHTML =
    '<img width="200" height="150" src="https://img.example/s.jpg" srcset="https://img.example/s.jpg 480w, https://img.example/l.jpg 2160w" alt="Hero">';
  answerMenuMessage({ type: PAGE_QUERY, what: "images" }, document, respond);
  expect(respond).toHaveBeenLastCalledWith({
    title: "Gallery",
    images: [{ url: "https://img.example/l.jpg", visible: "https://img.example/s.jpg", alt: "Hero" }],
  });
  respond.mockClear();
  answerMenuMessage({ type: NOTICE_COMMAND, text: 3 }, document, respond);
  answerMenuMessage(null, document, respond);
  expect(respond).not.toHaveBeenCalled();
});

test("XDWL-292 AC1: images menu posts the largest responsive image via POST /resolutions and opens V24", async () => {
  const s = setup({
    page: () => ({
      title: "Album",
      images: [
        null,
        { url: 42 },
        { url: "ftp://bad.example/a.jpg" },
        { url: "https://img.example/2160.jpg", visible: "https://img.example/480.jpg", alt: "View" },
        { url: "https://img.example/plain.png", visible: "https://img.example/plain.png", alt: "" },
        { url: "https://img.example/bare.png" },
      ],
    }),
    call: async (_method, path) => {
      if (path === "/link-checks") {
        return [{ link: "https://img.example/2160.jpg", alive: true, size: 5000, code: null }];
      }
      return { id: "res_img_1" };
    },
  });
  await runMenu("images", { pageUrl: PAGE }, TAB, s.tools);
  expect(s.askPage).toHaveBeenCalledWith(5, { type: PAGE_QUERY, what: "images" });
  expect(s.call).toHaveBeenNthCalledWith(1, "POST", "/link-checks", {
    links: ["https://img.example/2160.jpg"],
  });
  expect(s.call).toHaveBeenNthCalledWith(2, "POST", "/resolutions", {
    links: [PAGE],
    html: '<!doctype html><html><head><title>Album</title></head><body><img src="https://img.example/2160.jpg" alt="View"><img src="https://img.example/plain.png"><img src="https://img.example/bare.png"></body></html>',
  });
  expect(s.open).toHaveBeenCalledWith(`${ENGINE}/downloads/add/files?id=res_img_1`);
  expect(s.log).not.toHaveBeenCalled();
});

test("XDWL-292 AC2: images menu falls back to visible image and logs image.fallback when widest returns 404", async () => {
  const s = setup({
    page: () => ({
      images: [{ url: "https://img.example/2160.jpg", visible: "https://img.example/480.jpg" }],
    }),
    call: async (_method, path) => {
      if (path === "/link-checks") {
        return [{ link: "https://img.example/2160.jpg", alive: false, size: null, code: "source.missing" }];
      }
      return { id: "res_img_2" };
    },
  });
  await runMenu("images", {}, TAB, s.tools);
  expect(s.call).toHaveBeenNthCalledWith(2, "POST", "/resolutions", {
    links: [PAGE],
    html: '<!doctype html><html><body><img src="https://img.example/480.jpg"></body></html>',
  });
  expect(s.log).toHaveBeenCalledWith("image.fallback");
  expect(s.open).toHaveBeenCalledWith(`${ENGINE}/downloads/add/files?id=res_img_2`);

  // Also works without an explicit log callback on MenuTools
  const quiet = setup({
    withLog: false,
    page: () => ({
      images: [{ url: "https://img.example/2160.jpg", visible: "https://img.example/480.jpg" }],
    }),
    call: async (_method, path) => {
      if (path === "/link-checks") {
        return [{ link: "https://img.example/2160.jpg", alive: false, size: null, code: "source.missing" }];
      }
      return { id: "res_img_3" };
    },
  });
  await runMenu("images", { pageUrl: PAGE }, TAB, quiet.tools);
  expect(quiet.open).toHaveBeenCalledWith(`${ENGINE}/downloads/add/files?id=res_img_3`);
});

test("images menu shows a notice and sends nothing when the page has no images or cannot be read", async () => {
  const empty = setup({ page: () => ({ images: [] }) });
  await runMenu("images", { pageUrl: PAGE }, TAB, empty.tools);
  expect(empty.tell).toHaveBeenCalledWith(5, NO_IMAGES_ON_PAGE);
  expect(empty.call).not.toHaveBeenCalled();

  const blind = setup();
  await runMenu("images", { pageUrl: PAGE }, TAB, blind.tools);
  expect(blind.tell).toHaveBeenCalledWith(5, NO_IMAGES_ON_PAGE);

  const nonHttp = setup();
  await runMenu("images", {}, { id: 5, url: "chrome://settings" }, nonHttp.tools);
  await runMenu("images", {}, { id: 5 }, nonHttp.tools);
  expect(nonHttp.tell).toHaveBeenCalledWith(5, NOTHING_TO_DOWNLOAD);
  expect(nonHttp.call).not.toHaveBeenCalled();
});
