import { createHash } from "node:crypto";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ENGINE_ORIGIN,
  HEALTH_GAP_MS,
  NOTICE_MS,
  SKIP_KEY,
  UNREACHABLE_MS,
  baseName,
  chooseTab,
  consumeDownload,
  decorate,
  detailLine,
  forgetSkip,
  handBackShown,
  handoffKey,
  knownSize,
  languageOf,
  loadNotice,
  noteHealth,
  noticeFacts,
  noticeForConfirmed,
  probeHealth,
  quoteRevision,
  raceTimeout,
  readCaptureId,
  readDownload,
  readSkips,
  rememberSkip,
  returnToBrowser,
  samePage,
  sampleFacts,
  sampleNotice,
  schemeOf,
  seedFromItem,
  sizeLabel,
  takeSkip,
  viewAddress,
  visibleFor,
  watchHealth,
  words,
  type Caller,
  type HandState,
  type NoticeFacts,
  type ReturnTools,
  type SessionArea,
} from "./notice.ts";

afterEach(() => {
  vi.useRealTimers();
});

function memory(initial: Record<string, unknown> = {}): SessionArea & { data: Record<string, unknown> } {
  const data: Record<string, unknown> = { ...initial };
  return {
    data,
    async get(keys) {
      if (keys === null) return { ...data };
      const list = Array.isArray(keys) ? keys : [keys];
      const found: Record<string, unknown> = {};
      for (const key of list) {
        if (key in data) found[key] = data[key];
      }
      return found;
    },
    async set(items) {
      Object.assign(data, items);
    },
  };
}

function digest(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function zipBytes(): Uint8Array {
  const bytes = new Uint8Array(64);
  bytes.set([0x50, 0x4b, 0x03, 0x04]);
  bytes[10] = 7;
  return bytes;
}

describe("V68 and V69 words and sample", () => {
  it("keeps the Vietnamese and English notice copy", () => {
    expect(words("vi")).toEqual({
      title: "Đang tải bằng app",
      view: "Xem",
      browser: "Để trình duyệt tải",
      lost: "App không liên lạc được. Không mất gì; thao tác cần app tạm khóa.",
      cookieHelp: "Hãy cấp quyền Cookie và quyền truy cập trang web này trong cài đặt tiện ích để hỗ trợ tải tệp cần đăng nhập.",
    });
    expect(words("en")).toEqual({
      title: "Downloading with the app",
      view: "View",
      browser: "Let the browser do it",
      lost: "The app cannot be reached. Nothing is lost; actions that need it are off.",
      cookieHelp: "Grant the Cookie permission and access to this site in extension settings to help with downloads that need sign-in.",
    });
    expect(detailLine("node-v24.11.0-x64.msi", 31_000_000, "vi")).toBe("node-v24.11.0-x64.msi · 31 MB");
    expect(detailLine("node-v24.11.0-x64.msi", 31_000_000, "en")).toBe("node-v24.11.0-x64.msi · 31 MB");
    expect(sampleNotice("en", "dark").name).toBe("node-v24.11.0-x64.msi");
  });

  it("picks English only when the language tag starts with en", () => {
    expect(languageOf("en")).toBe("en");
    expect(languageOf("EN-us")).toBe("en");
    expect(languageOf("vi")).toBe("vi");
    expect(languageOf("")).toBe("vi");
    expect(schemeOf(true)).toBe("dark");
    expect(schemeOf(false)).toBe("light");
  });

  it("hides hand-back for a POST, a one-time link, or a missing link", () => {
    expect(handBackShown("GET", false, "https://files.example/a.zip")).toBe(true);
    expect(handBackShown("post", false, "https://files.example/a.zip")).toBe(false);
    expect(handBackShown("GET", true, "https://files.example/a.zip")).toBe(false);
    expect(handBackShown("GET", false, "")).toBe(false);
  });

  it("formats sizes the way the disk makers count", () => {
    expect(sizeLabel(0, "vi")).toBe("0 B");
    expect(sizeLabel(999, "en")).toBe("999 B");
    expect(sizeLabel(1_500, "vi")).toBe("1,5 KB");
    expect(sizeLabel(1_500, "en")).toBe("1.5 KB");
    expect(sizeLabel(12_400_000, "vi")).toBe("12,4 MB");
    expect(sizeLabel(5_900_000_000, "en")).toBe("5.9 GB");
    expect(sizeLabel(1_000_000_000_000, "en")).toBe("1 TB");
    expect(detailLine("", 10, "vi")).toBe("");
    expect(detailLine("notes.txt", null, "en")).toBe("notes.txt");
  });

  it("builds the Web UI address and quotes the revision for If-Match", () => {
    expect(viewAddress("")).toBe(`${ENGINE_ORIGIN}/downloads`);
    expect(viewAddress("a/b")).toBe(`${ENGINE_ORIGIN}/downloads/a%2Fb/overview`);
    expect(viewAddress("dl_1", "http://127.0.0.1:17481")).toBe("http://127.0.0.1:17481/downloads/dl_1/overview");
    expect(quoteRevision(4)).toBe('"4"');
  });

  it("keeps the last path segment on either separator", () => {
    expect(baseName("node-v24.11.0-x64.msi")).toBe("node-v24.11.0-x64.msi");
    expect(baseName("C:\\Downloads\\a.zip")).toBe("a.zip");
    expect(baseName("/tmp/a.zip")).toBe("a.zip");
    expect(knownSize(-1)).toBeNull();
    expect(knownSize(0)).toBeNull();
    expect(knownSize(12)).toBe(12);
  });

  it("seeds a notice from the browser download", () => {
    expect(seedFromItem({ url: "https://files.example/a.zip", filename: "C:\\a.zip", fileSize: -1 }, 5)).toEqual({
      name: "a.zip",
      size: null,
      link: "https://files.example/a.zip",
      method: "GET",
      once: false,
      shownAt: 5,
    });
    expect(
      seedFromItem({ url: "https://files.example/old", finalUrl: "https://files.example/new", fileSize: 0 }, 6).link,
    ).toBe("https://files.example/new");
    expect(seedFromItem({ url: "https://files.example/a.zip" }, 1).name).toBe("");
  });
});

describe("how long the notice stays", () => {
  it("stays for the remaining time and pauses while the app cannot be reached", () => {
    expect(visibleFor(0, 1_000, false)).toBe(NOTICE_MS - 1_000);
    expect(visibleFor(0, NOTICE_MS, false)).toBe(NOTICE_MS);
    expect(visibleFor(0, NOTICE_MS + 1, true)).toBeNull();
  });

  it("marks the app unreachable only after five seconds of failure", () => {
    expect(noteHealth(1, true, 9_000)).toEqual({ since: null, unreachable: false });
    expect(noteHealth(null, false, 2_000)).toEqual({ since: 2_000, unreachable: false });
    expect(noteHealth(0, false, UNREACHABLE_MS)).toEqual({ since: 0, unreachable: true });
    expect(noteHealth(1_000, false, 2_000)).toEqual({ since: 1_000, unreachable: false });
  });
});

describe("which tab shows the notice", () => {
  it("matches origin, path, and search, and ignores the hash", () => {
    expect(samePage("https://example/a?x=1#top", "")).toBe(false);
    expect(samePage("https://example/a?x=1#one", "https://example/a?x=1#two")).toBe(true);
    expect(samePage("https://example/a?x=1", "https://example/b?x=1")).toBe(false);
    expect(samePage("%%%", "%%%")).toBe(true);
    expect(samePage("%%%", "other")).toBe(false);
  });

  it("prefers the tab that started the download", () => {
    const pages = [
      { tabId: 1, href: "https://example/other" },
      { tabId: 2, href: "https://example/file" },
    ];
    expect(chooseTab(pages, "https://example/file", 1)).toBe(2);
    expect(chooseTab(pages, "", 1)).toBe(1);
    expect(chooseTab(pages, "https://missing", null)).toBeNull();
  });
});

describe("notice facts", () => {
  it("rejects a value that is not a notice", () => {
    expect(noticeFacts(null)).toBeNull();
    expect(noticeFacts("no")).toBeNull();
    expect(noticeFacts({ ...sampleFacts(), once: "yes" })).toBeNull();
    expect(noticeFacts({ ...sampleFacts(), shownAt: "0" })).toBeNull();
    expect(noticeFacts({ ...sampleFacts(), revision: "1" })).toBeNull();
    expect(noticeFacts({ ...sampleFacts(), size: "1" })).toBeNull();
    expect(noticeFacts({ ...sampleFacts(), downloadId: 1 })).toBeNull();
  });

  it("accepts a notice with numbers or nulls", () => {
    const facts = sampleFacts();
    expect(noticeFacts(facts)).toEqual(facts);
    const empty: NoticeFacts = { ...facts, revision: null, size: null };
    expect(noticeFacts(empty)).toEqual(empty);
    expect(decorate(facts, "vi", "light", false).unreachable).toBe(false);
  });

  it("reads a download row and nothing else", () => {
    expect(readDownload(null)).toBeNull();
    expect(readDownload({ id: 1 })).toBeNull();
    expect(readDownload({ id: "dl", name: 1, url: "https://a", revision: 1 })).toBeNull();
    expect(readDownload({ id: "dl", name: "a", url: 1, revision: 1 })).toBeNull();
    expect(readDownload({ id: "dl", name: "a", url: "https://a", revision: "1" })).toBeNull();
    expect(readDownload({ id: "dl", name: "a", url: "https://a", revision: 2 })).toEqual({
      id: "dl",
      name: "a",
      size: null,
      url: "https://a",
      revision: 2,
    });
    expect(readDownload({ id: "dl", name: "a", url: "https://a", revision: 2, size: "no" })?.size).toBeNull();
    expect(readDownload({ id: "dl", name: "a", url: "https://a", revision: 2, size: 8 })?.size).toBe(8);
  });

  it("reads the capture id stored by the handoff", () => {
    expect(handoffKey(7)).toBe("handoff:7");
    expect(readCaptureId(null)).toBeNull();
    expect(readCaptureId("x")).toBeNull();
    expect(readCaptureId({})).toBeNull();
    expect(readCaptureId({ captureId: 1 })).toBeNull();
    expect(readCaptureId({ captureId: "cap_1" })).toBe("cap_1");
  });
});

describe("loading a confirmed download", () => {
  const seed = seedFromItem({ url: "https://files.example/seed.zip", filename: "seed.zip", fileSize: 4 }, 9);

  it("fills the notice from the capture and the download", async () => {
    const call: Caller["call"] = async (_method, path) => {
      if (path === "/captures/cap%2F1") return { download_id: "dl/1" };
      if (path === "/downloads/dl%2F1") return { id: "dl/1", name: "a.zip", size: 8, url: "https://cdn.example/a.zip", revision: 3 };
      throw new Error(path);
    };
    const facts = await loadNotice(call, "cap/1", seed);
    expect(facts.downloadId).toBe("dl/1");
    expect(facts.name).toBe("a.zip");
    expect(facts.link).toBe("https://cdn.example/a.zip");
    expect(facts.revision).toBe(3);
    expect(facts.shownAt).toBe(9);
  });

  it("keeps the seed when the capture has no download yet", async () => {
    const call: Caller["call"] = async () => ({ download_id: 4 });
    const facts = await loadNotice(call, "cap", seed);
    expect(facts.downloadId).toBe("");
    expect(facts.name).toBe("seed.zip");
  });

  it("keeps the download id when the download body is unusable", async () => {
    const call: Caller["call"] = async (_method, path) => (path.startsWith("/captures/") ? { download_id: "dl_1" } : { id: 1 });
    const facts = await loadNotice(call, "cap", seed);
    expect(facts).toMatchObject({ downloadId: "dl_1", revision: null, name: "seed.zip" });
  });

  it("keeps the seed when the engine does not answer", async () => {
    const call: Caller["call"] = async () => {
      throw new Error("down");
    };
    expect((await loadNotice(call, "cap", seed)).name).toBe("seed.zip");
  });

  it("reads the handoff record for a confirmed browser download", async () => {
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    const call: Caller["call"] = async (_method, path) => {
      if (path.startsWith("/captures/")) return { download_id: "dl_1" };
      return { id: "dl_1", name: "a.zip", size: null, url: "https://files.example/a.zip", revision: 1 };
    };
    const facts = await noticeForConfirmed(area, call, 7, seed);
    expect(facts?.downloadId).toBe("dl_1");
    expect(await noticeForConfirmed(memory(), call, 7, seed)).toBeNull();
    const broken: SessionArea = {
      get: () => Promise.reject(new Error("closed")),
      set: () => Promise.resolve(),
    };
    expect(await noticeForConfirmed(broken, call, 7, seed)).toBeNull();
    expect(await noticeForConfirmed(memory({ "handoff:7": { captureId: 1 } }), call, 7, seed)).toBeNull();
  });
});

describe("AC2 give the file back to the browser", () => {
  const hand: HandState = { downloadId: "dl 1", link: "https://files.example/a.zip", revision: 4, browserStarted: false };

  function script(reply: (method: string, path: string) => unknown): { tools: ReturnTools; calls: string[]; downloaded: string[] } {
    const calls: string[] = [];
    const downloaded: string[] = [];
    const tools: ReturnTools = {
      call: async (method, path, _body, headers) => {
        calls.push(`${method} ${path} ${(headers ?? []).map((pair) => pair.join("=")).join(",")}`);
        return reply(method, path) as never;
      },
      download: async (link) => {
        downloaded.push(link);
        return 9;
      },
      remember: async () => undefined,
      forget: async () => undefined,
    };
    return { tools, calls, downloaded };
  }

  it("downloads the whole ZIP in the browser before the engine deletes its copy and any part", async () => {
    const zip = zipBytes();
    const engine = new Map<string, Uint8Array>([
      ["dl 1", zip],
      ["dl 1.part", zip.slice(0, 8)],
    ]);
    const browser = new Map<number, Uint8Array>();
    const order: string[] = [];
    const result = await returnToBrowser(hand, {
      call: async (method, path, _body, headers) => {
        expect(method).toBe("DELETE");
        expect(path).toBe("/downloads/dl%201?files=delete");
        expect(headers).toEqual([["If-Match", '"4"']]);
        order.push("delete");
        engine.clear();
        return undefined;
      },
      download: async (link) => {
        order.push("download");
        expect(link).toBe(hand.link);
        browser.set(9, zip);
        return 9;
      },
      remember: async (link) => {
        order.push(`remember:${link}`);
      },
      forget: async () => {
        order.push("forget");
      },
    });
    expect(order).toEqual([`remember:${hand.link}`, "download", "delete"]);
    expect(result.removed).toBe(true);
    expect(digest(browser.get(9) ?? new Uint8Array())).toBe(digest(zip));
    expect([...engine.keys()]).toEqual([]);
  });

  it("leaves the engine file alone when the browser refuses the download", async () => {
    const forgotten: string[] = [];
    const result = await returnToBrowser(hand, {
      call: async () => {
        throw new Error("should not delete");
      },
      download: async () => {
        throw new Error("blocked");
      },
      remember: async () => undefined,
      forget: async (link) => {
        forgotten.push(link);
      },
    });
    expect(result).toMatchObject({ removed: false, browserStarted: false });
    expect(forgotten).toEqual([hand.link]);
  });

  it("still returns when forgetting the skip mark fails", async () => {
    const result = await returnToBrowser(hand, {
      call: async () => undefined,
      download: async () => {
        throw new Error("blocked");
      },
      remember: async () => undefined,
      forget: async () => {
        throw new Error("full");
      },
    });
    expect(result.removed).toBe(false);
  });

  it("does not start the browser download when the skip mark cannot be saved", async () => {
    const downloaded: string[] = [];
    const result = await returnToBrowser(hand, {
      call: async () => undefined,
      download: async (link) => {
        downloaded.push(link);
        return 1;
      },
      remember: async () => {
        throw new Error("session.missing");
      },
      forget: async () => undefined,
    });
    expect(downloaded).toEqual([]);
    expect(result.browserStarted).toBe(false);
  });

  it("retries the delete once with a fresh revision and does not download again", async () => {
    let deleted = 0;
    const { tools, downloaded } = script((method, path) => {
      if (method === "DELETE") {
        deleted += 1;
        if (deleted === 1) throw new Error("revision.old");
        return undefined;
      }
      if (path === "/downloads/dl%201") return { id: "dl 1", name: "a.zip", url: hand.link, revision: 8 };
      throw new Error(path);
    });
    const started = { ...hand, browserStarted: true };
    const result = await returnToBrowser(started, tools);
    expect(downloaded).toEqual([]);
    expect(result).toMatchObject({ removed: true, revision: 8, browserStarted: true });
  });

  it("keeps the browser copy when the engine delete never succeeds", async () => {
    const { tools } = script((method) => {
      if (method === "DELETE") throw new Error("busy");
      return { id: "dl 1", name: "a.zip", url: hand.link, revision: 5 };
    });
    const result = await returnToBrowser(hand, tools);
    expect(result).toMatchObject({ removed: false, browserStarted: true, revision: 5 });
  });

  it("keeps the previous revision when a fresh one cannot be read", async () => {
    const { tools } = script((method) => {
      if (method === "GET") throw new Error("down");
      throw new Error("revision.old");
    });
    const result = await returnToBrowser(hand, tools);
    expect(result).toMatchObject({ removed: false, revision: 4, browserStarted: true });
    const invalid = script((method) => (method === "GET" ? { id: 1 } : Promise.reject(new Error("old"))));
    const second = await returnToBrowser(hand, invalid.tools);
    expect(second).toMatchObject({ removed: false, revision: 4 });
  });
});

describe("skip list", () => {
  it("stores a link once and drops it when the browser starts that download", async () => {
    const area = memory();
    await rememberSkip(area, "https://files.example/a.zip");
    await rememberSkip(area, "https://files.example/a.zip");
    expect(area.data[SKIP_KEY]).toEqual(["https://files.example/a.zip"]);
    expect(await consumeDownload(area, { url: "https://other", finalUrl: "https://files.example/a.zip" })).toBe(true);
    expect(area.data[SKIP_KEY]).toEqual([]);
    expect(await consumeDownload(area, { url: "https://files.example/a.zip" })).toBe(false);
  });

  it("also matches the original url when the final url differs", async () => {
    const area = memory({ [SKIP_KEY]: ["https://files.example/a.zip", 4] });
    expect(readSkips(area.data[SKIP_KEY])).toEqual(["https://files.example/a.zip"]);
    expect(readSkips("no")).toEqual([]);
    expect(await consumeDownload(area, { url: "https://files.example/a.zip", finalUrl: "https://cdn.example/a.zip" })).toBe(true);
  });

  it("does not skip a normal download", async () => {
    expect(await consumeDownload(undefined, { url: "https://files.example/a.zip" })).toBe(false);
    const area = memory();
    expect(await consumeDownload(area, { url: "https://files.example/a.zip", finalUrl: "https://files.example/a.zip" })).toBe(false);
    const broken: SessionArea = {
      get: () => Promise.reject(new Error("closed")),
      set: () => Promise.resolve(),
    };
    expect(await consumeDownload(broken, { url: "https://files.example/a.zip" })).toBe(false);
  });

  it("forgets a mark that was saved and ignores one that was not", async () => {
    const area = memory({ [SKIP_KEY]: ["https://files.example/a.zip"] });
    await forgetSkip(area, "https://missing");
    expect(area.data[SKIP_KEY]).toEqual(["https://files.example/a.zip"]);
    await forgetSkip(area, "https://files.example/a.zip");
    expect(area.data[SKIP_KEY]).toEqual([]);
    expect(takeSkip(["a", "b", "a"], "a")).toEqual({ taken: true, urls: ["b"] });
    expect(takeSkip(["b"], "a").taken).toBe(false);
  });
});

describe("health probe", () => {
  it("resolves the race with the work or with the clock", async () => {
    await expect(raceTimeout(1_000, Promise.resolve(true))).resolves.toBe(true);
    await expect(raceTimeout(1_000, Promise.resolve(false))).resolves.toBe(false);
    await expect(raceTimeout(1_000, Promise.reject(new Error("down")))).resolves.toBe(false);
    vi.useFakeTimers();
    const pending = raceTimeout(UNREACHABLE_MS, new Promise<boolean>(() => undefined));
    await vi.advanceTimersByTimeAsync(UNREACHABLE_MS);
    await expect(pending).resolves.toBe(false);
  });

  it("AC3 a fast failure starts the five second clock", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(5_000);
    const reject = vi.fn(() => Promise.reject(new Error("down")));
    await expect(probeHealth(reject, null)).resolves.toEqual({ since: 5_000, unreachable: false });
    const boom = vi.fn(() => {
      throw new Error("boom");
    });
    await expect(probeHealth(boom, null)).resolves.toEqual({ since: 5_000, unreachable: false });
  });

  it("AC3 a probe that stays silent for five seconds is unreachable", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(1_000);
    const call = vi.fn(() => new Promise<unknown>(() => undefined));
    const pending = probeHealth(call, null);
    await vi.advanceTimersByTimeAsync(UNREACHABLE_MS);
    await expect(pending).resolves.toEqual({ since: 1_000, unreachable: true });
  });

  it("a later success clears the outage", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(9_000);
    const call = vi.fn(() => Promise.resolve({ status: "ok" }));
    await expect(probeHealth(call, 1_000)).resolves.toEqual({ since: null, unreachable: false });
  });

  it("polls while a notice is up and stops when it is gone", async () => {
    let open = true;
    let step = 0;
    const seen: boolean[] = [];
    const gates: Array<() => void> = [];
    const call = vi.fn(() => {
      step += 1;
      if (step === 1) return Promise.reject(new Error("down"));
      return Promise.resolve({});
    });
    const done = watchHealth(
      () => open,
      call,
      (health) => seen.push(health.unreachable),
      () =>
        new Promise((resolve) => {
          gates.push(resolve);
        }),
    );
    await vi.waitFor(() => expect(call).toHaveBeenCalledTimes(1));
    gates[0]?.();
    await vi.waitFor(() => expect(call).toHaveBeenCalledTimes(2));
    open = false;
    gates[1]?.();
    await done;
    expect(seen).toEqual([false, false]);
    expect(HEALTH_GAP_MS).toBe(1_000);
  });

  it("does not probe or wait when nothing is showing", async () => {
    const call = vi.fn(() => Promise.resolve({}));
    const wait = vi.fn(() => Promise.resolve());
    await watchHealth(() => false, call, () => undefined, wait);
    let open = true;
    const closing = vi.fn(() => {
      open = false;
      return Promise.resolve({});
    });
    await watchHealth(() => open, closing, () => undefined, wait);
    expect(call).not.toHaveBeenCalled();
    expect(wait).not.toHaveBeenCalled();
  });
});
