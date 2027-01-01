import { describe, expect, it } from "vitest";
import {
  CANCELS_KEY,
  REFUSED_KEY,
  WINDOW_MS,
  isOwnCancel,
  markOwnCancel,
  readCancels,
  readRefused,
  recordCancel,
  refuseSite,
  shouldOffer,
  watchUserCancels,
  type CancelArea,
} from "./cancels.ts";

const NOW = 1_000_000_000;
const SITE = "mail.google.com";

function area(start: Record<string, unknown> = {}): CancelArea & { data: Record<string, unknown> } {
  const data = { ...start };
  return {
    data,
    get: async (key) => ({ [key as string]: data[key as string] }),
    set: async (items) => {
      Object.assign(data, items);
    },
  };
}

describe("shouldOffer", () => {
  it("offers after two cancels on one site within 10 minutes", () => {
    const cancels = [{ site: SITE, at: NOW - 9 * 60_000 }, { site: SITE, at: NOW - 1_000 }];
    expect(shouldOffer(cancels, SITE, [], NOW)).toBe(true);
  });

  it("does not offer for one cancel", () => {
    expect(shouldOffer([{ site: SITE, at: NOW }], SITE, [], NOW)).toBe(false);
  });

  it("ignores cancels older than 10 minutes and counts the edge", () => {
    const old = [{ site: SITE, at: NOW - WINDOW_MS - 1 }, { site: SITE, at: NOW }];
    expect(shouldOffer(old, SITE, [], NOW)).toBe(false);
    const edge = [{ site: SITE, at: NOW - WINDOW_MS }, { site: SITE, at: NOW }];
    expect(shouldOffer(edge, SITE, [], NOW)).toBe(true);
  });

  it("ignores cancels from the future", () => {
    expect(shouldOffer([{ site: SITE, at: NOW + 5 }, { site: SITE, at: NOW + 6 }], SITE, [], NOW)).toBe(false);
  });

  it("counts each site apart", () => {
    const cancels = [{ site: SITE, at: NOW }, { site: "other.test", at: NOW }];
    expect(shouldOffer(cancels, SITE, [], NOW)).toBe(false);
  });

  it("does not offer again after a no, in any letter case", () => {
    const cancels = [{ site: SITE, at: NOW }, { site: SITE, at: NOW - 1 }];
    expect(shouldOffer(cancels, SITE, [SITE], NOW)).toBe(false);
    expect(shouldOffer(cancels, "MAIL.google.com", ["Mail.Google.com"], NOW)).toBe(false);
  });

  it("does not offer for an empty site", () => {
    expect(shouldOffer([{ site: "", at: NOW }, { site: "", at: NOW }], "", [], NOW)).toBe(false);
  });
});

describe("storing cancels", () => {
  it("records a cancel by the site of the link and keeps only the last 10 minutes", async () => {
    const store = area({ [CANCELS_KEY]: [{ site: SITE, at: NOW - WINDOW_MS - 5 }, { site: "x.test", at: NOW - 5 }] });
    await recordCancel(store, "https://mail.google.com/a/file.zip", NOW);
    expect(store.data[CANCELS_KEY]).toEqual([{ site: "x.test", at: NOW - 5 }, { site: SITE, at: NOW }]);
  });

  it("ignores a link without a site and a missing store", async () => {
    const store = area();
    await recordCancel(store, "not a link", NOW);
    await recordCancel(undefined, "https://a.test/", NOW);
    expect(store.data[CANCELS_KEY]).toBeUndefined();
  });

  it("never fails the caller when the store throws", async () => {
    const broken: CancelArea = { get: async () => { throw new Error("x"); }, set: async () => { throw new Error("x"); } };
    await expect(recordCancel(broken, "https://a.test/", NOW)).resolves.toBeUndefined();
    await expect(refuseSite(broken, "a.test")).resolves.toBeUndefined();
    await expect(readCancels(broken)).resolves.toEqual([]);
    await expect(readRefused(broken)).resolves.toEqual([]);
  });

  it("reads only well formed rows", async () => {
    const store = area({ [CANCELS_KEY]: [{ site: SITE, at: 1 }, { site: 3, at: 1 }, null, { site: SITE }], [REFUSED_KEY]: ["a.test", 4] });
    expect(await readCancels(store)).toEqual([{ site: SITE, at: 1 }]);
    expect(await readRefused(store)).toEqual(["a.test"]);
    expect(await readCancels(undefined)).toEqual([]);
    expect(await readRefused(undefined)).toEqual([]);
    expect(await readCancels(area({ [CANCELS_KEY]: "bad" }))).toEqual([]);
    expect(await readRefused(area({ [REFUSED_KEY]: "bad" }))).toEqual([]);
  });

  it("remembers a no once", async () => {
    const store = area();
    await refuseSite(store, "Mail.Google.com");
    await refuseSite(store, SITE);
    await refuseSite(store, "");
    await refuseSite(undefined, SITE);
    expect(store.data[REFUSED_KEY]).toEqual([SITE]);
  });
});

describe("watchUserCancels", () => {
  function downloads() {
    const listeners: ((delta: { id: number; error?: { current?: string } }) => void)[] = [];
    return {
      listeners,
      api: { onChanged: { addListener: (l: (typeof listeners)[number]) => void listeners.push(l) }, search: async (q: { id: number }) => [{ id: q.id, url: "https://mail.google.com/x.zip", finalUrl: "https://mail.google.com/x.zip" }] },
    };
  }

  it("records a download the user cancelled in the browser", async () => {
    const store = area();
    const fake = downloads();
    watchUserCancels({ downloads: fake.api, area: () => store, ours: () => false, now: () => NOW });
    fake.listeners[0]!({ id: 4, error: { current: "USER_CANCELED" } });
    await new Promise((r) => setTimeout(r, 0));
    expect(store.data[CANCELS_KEY]).toEqual([{ site: SITE, at: NOW }]);
  });

  it("ignores other changes, our own cancels and vanished downloads", async () => {
    const store = area();
    const fake = downloads();
    let ours = true;
    const none = { ...fake.api, search: async () => [] };
    watchUserCancels({ downloads: fake.api, area: () => store, ours: () => ours, now: () => NOW });
    watchUserCancels({ downloads: none, area: () => store, ours: () => false, now: () => NOW });
    fake.listeners[0]!({ id: 4 });
    fake.listeners[0]!({ id: 4, error: { current: "NETWORK_FAILED" } });
    fake.listeners[0]!({ id: 4, error: { current: "USER_CANCELED" } });
    fake.listeners[1]!({ id: 4, error: { current: "USER_CANCELED" } });
    ours = false;
    await new Promise((r) => setTimeout(r, 0));
    expect(store.data[CANCELS_KEY]).toBeUndefined();
  });

  it("never throws when the lookup fails", async () => {
    const store = area();
    const fake = downloads();
    const failing = { ...fake.api, search: async () => { throw new Error("x"); } };
    watchUserCancels({ downloads: failing, area: () => store, ours: () => false, now: () => NOW });
    fake.listeners[0]?.({ id: 1, error: { current: "USER_CANCELED" } });
    expect(store.data[CANCELS_KEY]).toBeUndefined();
  });
});

describe("own cancels", () => {
  it("knows the downloads the extension cancelled itself", () => {
    markOwnCancel(77);
    expect(isOwnCancel(77)).toBe(true);
    expect(isOwnCancel(78)).toBe(false);
  });
});
