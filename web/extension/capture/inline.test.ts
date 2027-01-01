import { describe, expect, it, vi } from "vitest";
import { opensInline, watchInline, type CapturePolicy, type InlineDetails, type InlineTools } from "./inline.ts";

const policy: CapturePolicy = {
  enabled: true,
  types: ["application/pdf", "audio/*", "video/*"],
  min_bytes: 0,
  skip_sites: [],
  hidden_button_sites: [],
  bypass_key: "alt",
  private_windows: false,
  take_inline: true,
  clipboard: false,
  update_rules: false,
  site_rules: [],
  revision: 1,
};

function response(extra: Partial<InlineDetails> = {}): InlineDetails {
  return {
    url: "https://files.test/manual.pdf",
    type: "main_frame",
    frameId: 0,
    tabId: 12,
    method: "GET",
    statusCode: 200,
    responseHeaders: [{ name: "content-type", value: "application/pdf" }],
    ...extra,
  };
}

function rig(options: {
  browser?: "chrome" | "edge" | "firefox";
  allowed?: boolean;
  policy?: CapturePolicy;
  download?: () => Promise<number>;
} = {}) {
  let listener: ((details: InlineDetails) => unknown) | undefined;
  const addListener = vi.fn((callback: typeof listener) => {
    listener = callback;
  });
  const webRequestApi = { onHeadersReceived: { addListener } };
  const contains = vi.fn(async () => options.allowed ?? true);
  let policyCalls = 0;
  const offers: { tabId: number; url: string; type: string }[] = [];
  const downloads: string[] = [];
  const cleared: number[] = [];
  const tools: InlineTools = {
    browser: options.browser ?? "chrome",
    permissions: { contains },
    webRequest: () => webRequestApi,
    policy: async () => {
      policyCalls += 1;
      return options.policy ?? policy;
    },
    download: async (url) => {
      downloads.push(url);
      return options.download?.() ?? 17;
    },
    offer: async (offer) => {
      offers.push(offer);
    },
    clearOffer: async (tabId) => {
      cleared.push(tabId);
    },
  };
  return {
    tools,
    addListener,
    contains,
    offers,
    downloads,
    cleared,
    policyCalls: () => policyCalls,
    fire: (details: InlineDetails) => listener?.(details),
  };
}

describe("opensInline", () => {
  it("accepts configured top-level PDF, audio, and video responses unless they are attachments", () => {
    expect(opensInline({ type: "application/pdf", frame: "top" }, policy)).toBe(true);
    expect(opensInline({ type: "audio/mpeg; codecs=mp3", disposition: "inline; filename=song.mp3", frame: "top" }, policy)).toBe(true);
    expect(opensInline({ type: "video/mp4", frame: "top" }, policy)).toBe(true);
    expect(opensInline({ type: "audio/mpeg", frame: "top" }, { ...policy, types: ["audio"] })).toBe(true);
    expect(opensInline({ type: "video/mp4", frame: "top" }, { ...policy, types: ["video"] })).toBe(true);
    expect(opensInline({ type: "application/pdf", disposition: "attachment; filename=a.pdf", frame: "top" }, policy)).toBe(false);
  });

  it("does not take embedded responses or responses disabled by policy", () => {
    expect(opensInline({ type: "application/pdf", frame: "sub" }, policy)).toBe(false);
    expect(opensInline({ type: "application/pdf", frame: "top" }, { ...policy, enabled: false })).toBe(false);
    expect(opensInline({ type: "application/pdf", frame: "top" }, { ...policy, take_inline: false })).toBe(false);
    expect(opensInline({ type: "text/html", frame: "top" }, policy)).toBe(false);
    expect(opensInline({ type: "", frame: "top" }, policy)).toBe(false);
    expect(opensInline({ type: "application/pdf", frame: "top" }, { ...policy, types: [] })).toBe(false);
    expect(opensInline({ type: "application/pdf", frame: "top" }, { ...policy, types: ["pdf"] })).toBe(true);
  });
});

describe("watchInline", () => {
  it("AC1 Firefox takes a top-level PDF and cancels the browser tab response", async () => {
    const fake = rig({ browser: "firefox" });
    await watchInline(fake.tools);
    expect(fake.contains).toHaveBeenCalledWith({
      permissions: ["webRequest", "webRequestBlocking"],
      origins: ["<all_urls>"],
    });
    expect(fake.addListener.mock.calls[0]?.[2]).toEqual(["responseHeaders", "blocking"]);
    await expect(fake.fire(response())).resolves.toEqual({ cancel: true });
    expect(fake.downloads).toEqual(["https://files.test/manual.pdf"]);
    expect(fake.offers).toEqual([]);
  });

  it("AC1 Chrome and Edge offer a top-level PDF from the toolbar popup", async () => {
    for (const browser of ["chrome", "edge"] as const) {
      const fake = rig({ browser });
      await watchInline(fake.tools);
      expect(fake.addListener.mock.calls[0]?.[2]).toEqual(["responseHeaders"]);
      await fake.fire(response());
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
      expect(fake.offers).toEqual([{ tabId: 12, url: "https://files.test/manual.pdf", type: "application/pdf" }]);
      expect(fake.downloads).toEqual([]);
      expect(fake.cleared).toEqual([]);
    }
  });

  it("AC2 ignores an embedded PDF, so no bar or browser capture is created", async () => {
    for (const browser of ["chrome", "firefox"] as const) {
      const fake = rig({ browser });
      await watchInline(fake.tools);
      const result = fake.fire(response({ type: "sub_frame", frameId: 1 }));
      if (result instanceof Promise) await result;
      expect(fake.offers).toEqual([]);
      expect(fake.downloads).toEqual([]);
      expect(fake.cleared).toEqual([]);
      expect(fake.policyCalls()).toBe(0);
    }
  });

  it("requires all-site response permission and leaves the response alone without it", async () => {
    const fake = rig({ allowed: false });
    await watchInline(fake.tools);
    expect(fake.addListener).not.toHaveBeenCalled();
    expect(fake.fire(response())).toBeUndefined();
  });

  it("keeps attachments, other requests, and disallowed private requests in the browser", async () => {
    const privatePolicy = { ...policy, private_windows: false };
    const firefox = rig({ browser: "firefox", policy: privatePolicy });
    await watchInline(firefox.tools);
    const attachment = firefox.fire(response({ responseHeaders: [{ name: "content-disposition", value: "attachment" }] }));
    if (attachment instanceof Promise) await attachment;
    const embedded = firefox.fire(response({ type: "sub_frame", frameId: 2 }));
    if (embedded instanceof Promise) await embedded;
    const privateWindow = firefox.fire(response({ incognito: true }));
    if (privateWindow instanceof Promise) await privateWindow;
    const post = firefox.fire(response({ method: "POST" }));
    if (post instanceof Promise) await post;
    expect(firefox.downloads).toEqual([]);
    const tabless = firefox.fire(response({ tabId: -1 }));
    if (tabless instanceof Promise) await tabless;
    const defaultMethod = firefox.fire(response({ method: undefined }));
    if (defaultMethod instanceof Promise) await defaultMethod;
    expect(firefox.downloads).toEqual(["https://files.test/manual.pdf"]);
  });

  it("honors byte thresholds, site skips, and site-specific take_inline rules", async () => {
    const base = { ...policy, min_bytes: 12 };
    const small = rig({ policy: base });
    await watchInline(small.tools);
    await small.fire(response({ responseHeaders: [{ name: "content-type", value: "application/pdf" }, { name: "content-length", value: "11" }] }));
    expect(small.offers).toEqual([]);

    const skipped = rig({ policy: { ...policy, skip_sites: ["files.test"] } });
    await watchInline(skipped.tools);
    await skipped.fire(response());
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(skipped.offers).toEqual([]);
    expect(skipped.cleared).toEqual([12]);

    const siteOff = rig({ policy: { ...policy, site_rules: [{ site: "files.test", types: ["application/pdf"], min_bytes: 0, take_inline: false }] } });
    await watchInline(siteOff.tools);
    await siteOff.fire(response());
    expect(siteOff.offers).toEqual([]);

    const parentRule = rig({ policy: { ...policy, site_rules: [{ site: "files.test", types: ["application/pdf"], min_bytes: 0, take_inline: false }] } });
    await watchInline(parentRule.tools);
    await parentRule.fire(response({ url: "https://sub.files.test/manual.pdf" }));
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(parentRule.offers).toEqual([]);

    const urlSite = rig({ policy: { ...policy, skip_sites: ["https://files.test/path"] } });
    await watchInline(urlSite.tools);
    await urlSite.fire(response());
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(urlSite.offers).toEqual([]);

    const emptySite = rig({ policy: { ...policy, skip_sites: [""] } });
    await watchInline(emptySite.tools);
    await emptySite.fire(response());
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(emptySite.offers).toHaveLength(1);
  });

  it("does not cancel Firefox navigation when creating the browser download fails", async () => {
    const fake = rig({ browser: "firefox", download: async () => Promise.reject(new Error("downloads unavailable")) });
    await watchInline(fake.tools);
    await expect(fake.fire(response())).resolves.toEqual({});
  });

  it("ignores a failed permission check", async () => {
    const fake = rig();
    fake.tools.permissions.contains = async () => {
      throw new Error("permission check failed");
    };
    await watchInline(fake.tools);
    expect(fake.addListener).not.toHaveBeenCalled();
  });

  it("does not access webRequest when the API is missing and does not register twice", async () => {
    const missing = rig();
    missing.tools.webRequest = () => undefined;
    await watchInline(missing.tools);
    expect(missing.addListener).not.toHaveBeenCalled();

    const installed = rig();
    await watchInline(installed.tools);
    await watchInline(installed.tools);
    expect(installed.addListener).toHaveBeenCalledTimes(1);
  });

  it("applies private-window policy and ignores a missing or undersized response length", async () => {
    const privateEnabled = rig({ browser: "firefox", policy: { ...policy, private_windows: true } });
    await watchInline(privateEnabled.tools);
    await expect(privateEnabled.fire(response({ incognito: true }))).resolves.toEqual({ cancel: true });

    const unknown = rig({ policy: { ...policy, min_bytes: 100 } });
    await watchInline(unknown.tools);
    await unknown.fire(response({ responseHeaders: [{ name: "content-type", value: "application/pdf" }, { name: "content-length", value: "invalid" }] }));
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(unknown.offers).toHaveLength(1);
  });

  it("does not offer media pages whose site hides the capture button", async () => {
    const fake = rig({ policy: { ...policy, hidden_button_sites: ["files.test"] } });
    await watchInline(fake.tools);
    await fake.fire(response());
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(fake.offers).toEqual([]);
  });

  it("leaves Chrome and Edge offers alone when storage rejects an offer", async () => {
    const fake = rig();
    fake.tools.offer = async () => Promise.reject(new Error("storage unavailable"));
    await watchInline(fake.tools);
    await fake.fire(response());
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(fake.downloads).toEqual([]);
  });

  it("checks policy only for eligible top-level media responses", async () => {
    const fake = rig();
    await watchInline(fake.tools);
    await fake.fire(response({ responseHeaders: [{ name: "content-type", value: "text/html" }] }));
    await fake.fire(response({ responseHeaders: undefined }));
    await fake.fire(response({ type: "media", responseHeaders: [{ name: "content-type", value: "video/mp4" }] }));
    expect(fake.policyCalls()).toBe(0);
    await fake.fire(response({ responseHeaders: [
      { name: "content-type", value: "application/pdf" },
      { name: "content-disposition", value: "inline" },
    ] }));
    await fake.fire(response({ responseHeaders: [{ name: "content-type", value: "audio/mpeg" }] }));
    await fake.fire(response({ responseHeaders: [{ name: "content-type", value: "video/mp4" }] }));
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(fake.offers).toHaveLength(3);
    expect(fake.policyCalls()).toBe(3);
  });

  it("ignores a storage failure while removing a stale offer", async () => {
    const fake = rig({ policy: { ...policy, enabled: false } });
    fake.tools.clearOffer = async () => Promise.reject(new Error("storage unavailable"));
    await watchInline(fake.tools);
    await fake.fire(response());
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(fake.offers).toEqual([]);
  });

  it("uses a content range total for the minimum size and rejects unsafe lengths", async () => {
    const fake = rig({ policy: { ...policy, min_bytes: 100 } });
    await watchInline(fake.tools);
    await fake.fire(response({ responseHeaders: [
      { name: "content-type", value: "application/pdf" },
      { name: "content-range", value: "bytes 0-9/120" },
      { name: "content-length", value: "10" },
    ] }));
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(fake.offers).toHaveLength(1);

    const unsafe = rig({ policy: { ...policy, min_bytes: 100 } });
    await watchInline(unsafe.tools);
    await unsafe.fire(response({ responseHeaders: [{ name: "content-type", value: "application/pdf" }, { name: "content-length", value: "9007199254740992" }] }));
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(unsafe.offers).toHaveLength(1);
  });

  it("ignores malformed URLs, non-success responses, and policy lookup errors", async () => {
    const badUrl = rig();
    await watchInline(badUrl.tools);
    await badUrl.fire(response({ url: "not a url" }));
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(badUrl.offers).toEqual([]);

    const status = rig();
    await watchInline(status.tools);
    await status.fire(response({ statusCode: 404 }));
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(status.offers).toEqual([]);

    const failed = rig();
    failed.tools.policy = async () => Promise.reject(new Error("engine unavailable"));
    await watchInline(failed.tools);
    await failed.fire(response());
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(failed.offers).toEqual([]);

    const misses: string[] = [];
    const bypassed = rig({ browser: "firefox" });
    bypassed.tools.keyHeld = () => true;
    bypassed.tools.reportMiss = async (miss) => {
      misses.push(miss.reason);
    };
    await watchInline(bypassed.tools);
    await expect(bypassed.fire(response())).resolves.toEqual({});
    expect(misses).toEqual(["key"]);
  });
});
