import { describe, expect, it, vi } from "vitest";
import {
  HELD_EVENT,
  HUMAN_CHECK,
  heldDownloadOf,
  needsCheck,
  reportMiss,
  verify,
  type ChallengeTools,
  type Held,
} from "./challenge.ts";

const held: Held = {
  id: "dl_1",
  url: "https://site.test/file.zip",
  name: "file.zip",
  page_url: "https://site.test/page",
  hold: { code: HUMAN_CHECK },
};

function fake(overrides: Partial<ChallengeTools> = {}) {
  const loaded = new Set<(tab: number) => void>();
  const closed = new Set<(tab: number) => void>();
  const call = vi.fn(async () => undefined as never);
  const tools: ChallengeTools = {
    call,
    openTab: vi.fn(async () => 7),
    stillChecks: vi.fn(async () => false),
    headersFor: vi.fn(async () => [{ name: "Cookie", value: "cf_clearance=ok" }]),
    onLoaded: (listener) => {
      loaded.add(listener);
      return () => loaded.delete(listener);
    },
    onClosed: (listener) => {
      closed.add(listener);
      return () => closed.delete(listener);
    },
    ...overrides,
  };
  return {
    tools,
    call,
    load: (tab: number) => loaded.forEach((listener) => listener(tab)),
    close: (tab: number) => closed.forEach((listener) => listener(tab)),
    listeners: () => loaded.size + closed.size,
  };
}

async function settle(): Promise<void> {
  await new Promise<void>((resolve) => setTimeout(resolve, 0));
}

describe("needsCheck", () => {
  it("is true only for a hold with source.human_check", () => {
    expect(needsCheck(held)).toBe(true);
    expect(needsCheck({ hold: { code: "vpn.down" } })).toBe(false);
    expect(needsCheck({ hold: null })).toBe(false);
  });
});

describe("verify", () => {
  it("AC1: sends the cookies and the wish to run when the tab shows no check any more", async () => {
    const world = fake();
    const done = verify(held, world.tools);
    await settle();
    world.load(7);
    await expect(done).resolves.toBe("released");
    expect(world.tools.openTab).toHaveBeenCalledWith("https://site.test/file.zip");
    expect(world.call).toHaveBeenCalledWith("PATCH", "/downloads/dl_1", {
      headers: [{ name: "Cookie", value: "cf_clearance=ok" }],
      desired_state: "running",
    });
    expect(world.listeners()).toBe(0);
  });

  it("AC1: waits while the page still shows the check and goes on after it is gone", async () => {
    let still = true;
    const world = fake({ stillChecks: vi.fn(async () => still) });
    const done = verify(held, world.tools);
    await settle();
    world.load(7);
    await settle();
    expect(world.call).not.toHaveBeenCalled();
    still = false;
    world.load(7);
    await expect(done).resolves.toBe("released");
  });

  it("AC2: closing the page without the check sends nothing and leaves the download held", async () => {
    vi.useFakeTimers();
    try {
      const world = fake({ stillChecks: vi.fn(async () => true) });
      const done = verify(held, world.tools);
      await vi.advanceTimersByTimeAsync(0);
      world.load(7);
      world.close(7);
      await expect(done).resolves.toBe("closed");
      await vi.advanceTimersByTimeAsync(5_000);
      expect(world.call).not.toHaveBeenCalled();
      expect(world.tools.headersFor).not.toHaveBeenCalled();
      expect(world.listeners()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("ignores events of other tabs and a load that is still being checked", async () => {
    let finishCheck: (value: boolean) => void = () => undefined;
    const world = fake({
      stillChecks: vi.fn(() => new Promise<boolean>((resolve) => (finishCheck = resolve))),
    });
    const done = verify(held, world.tools);
    await settle();
    world.load(9);
    world.close(9);
    world.load(7);
    world.load(7);
    expect(world.tools.stillChecks).toHaveBeenCalledTimes(1);
    finishCheck(false);
    await expect(done).resolves.toBe("released");
  });

  it("treats a page that cannot be read as still checking", async () => {
    const world = fake({ stillChecks: vi.fn(async () => Promise.reject(new Error("no access"))) });
    const done = verify(held, world.tools);
    await settle();
    world.load(7);
    await settle();
    expect(world.call).not.toHaveBeenCalled();
    world.close(7);
    await expect(done).resolves.toBe("closed");
  });

  it("fails when no tab opens, and when the engine refuses the new request", async () => {
    await expect(verify(held, fake({ openTab: vi.fn(async () => null) }).tools)).resolves.toBe("failed");
    const refused = fake();
    refused.call.mockRejectedValue(new Error("revision.old"));
    const done = verify(held, refused.tools);
    await settle();
    refused.load(7);
    await expect(done).resolves.toBe("failed");
  });
});

describe("heldDownloadOf", () => {
  it("reads the download of the module event and nothing else", () => {
    const event = { kind: "module", name: HELD_EVENT, data: { download_id: "dl_1" } };
    expect(heldDownloadOf(event)).toBe("dl_1");
    expect(heldDownloadOf({ ...event, name: "capture.return" })).toBeNull();
    expect(heldDownloadOf({ ...event, kind: "failed" })).toBeNull();
    expect(heldDownloadOf({ kind: "module", name: HELD_EVENT, data: {} })).toBeNull();
    expect(heldDownloadOf({ kind: "module", name: HELD_EVENT })).toBeNull();
    expect(heldDownloadOf(null)).toBeNull();
    expect(heldDownloadOf("text")).toBeNull();
  });
});

describe("reportMiss", () => {
  it("reports the link with the reason human_check", async () => {
    const call = vi.fn(async () => undefined as never);
    await reportMiss(held, call, () => new Date("2026-12-31T00:00:00Z"));
    expect(call).toHaveBeenCalledWith("POST", "/captures/missed", {
      at: "2026-12-31T00:00:00.000Z",
      link: "https://site.test/file.zip",
      page: "https://site.test/page",
      name: "file.zip",
      site: "site.test",
      reason: "human_check",
    });
    await reportMiss({ ...held, page_url: null }, call);
    expect(call.mock.calls[1]?.[2]).toMatchObject({ page: "" });
  });
});
