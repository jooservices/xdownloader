import { describe, expect, it, vi } from "vitest";
import { BridgeError } from "../bridge/port.ts";
import { offerDownload, type Capture, type OfferTools, type Started } from "./offer.ts";
import type { RequestContext } from "./context.ts";

const started: Started = {
  id: 7,
  url: "https://a.test/f.zip",
  finalUrl: "https://cdn.a.test/f.zip",
  referrer: "https://a.test/page",
  filename: "/home/me/Downloads/f.zip",
  fileSize: 1234,
  incognito: true,
};

const made: Capture = { id: "cap_1", state: "waiting", download_id: "dl_1", reason: null };

function tools(call: OfferTools["call"]): OfferTools & { pause: ReturnType<typeof vi.fn>; resume: ReturnType<typeof vi.fn> } {
  return { call, pause: vi.fn(async () => undefined), resume: vi.fn(async () => undefined) };
}

/** An engine that makes one capture for a key within 3 seconds. */
function engine() {
  const seen = new Map<string, Capture>();
  const calls: { path: string; headers: [string, string][] }[] = [];
  const call = (async (_method: string, path: string, _body?: unknown, headers: [string, string][] = []) => {
    calls.push({ path, headers });
    const key = headers[0]?.[1] ?? "";
    const known = seen.get(key) ?? { ...made, id: `cap_${String(seen.size + 1)}` };
    seen.set(key, known);
    return known;
  }) as OfferTools["call"];
  return { call, seen, calls };
}

describe("AC1 one click is one capture", () => {
  it("sends the same Idempotency-Key for two events of one click", async () => {
    const fake = engine();
    const both = tools(fake.call);
    const [first, second] = await Promise.all([offerDownload(both, started), offerDownload(both, { ...started, id: 8 })]);
    expect(fake.calls).toHaveLength(2);
    expect(fake.calls[0]?.headers).toEqual(fake.calls[1]?.headers);
    expect(fake.calls[0]?.headers[0]?.[0]).toBe("Idempotency-Key");
    expect(fake.calls[0]?.headers[0]?.[1]).toMatch(/^[0-9a-f]{64}$/);
    expect(fake.seen.size).toBe(1);
    expect(first?.id).toBe(second?.id);
  });

  it("sends another key for another link", async () => {
    const fake = engine();
    const both = tools(fake.call);
    await offerDownload(both, started);
    await offerDownload(both, { ...started, finalUrl: undefined });
    expect(fake.seen.size).toBe(2);
  });

  it("holds the download and sends what the browser knows", async () => {
    const call = vi.fn(async () => made);
    const held = tools(call as unknown as OfferTools["call"]);
    expect(await offerDownload(held, started)).toBe(made);
    expect(held.pause).toHaveBeenCalledWith(7);
    expect(held.resume).not.toHaveBeenCalled();
    expect(call.mock.calls[0]?.slice(0, 3)).toEqual([
      "POST",
      "/captures",
      {
        link: "https://cdn.a.test/f.zip",
        method: "GET",
        page: "https://a.test/page",
        headers: [],
        size: 1234,
        name: "f.zip",
        private: true,
      },
    ]);
  });

  it("passes browser request context headers to the capture", async () => {
    const call = vi.fn(async () => made);
    const headers = [
      { name: "Cookie", value: "sid=secret" },
      { name: "Referer", value: "https://a.test/page" },
    ];
    const context: RequestContext = {
      headers,
      cookiePermission: true,
      proxy: { type: "socks5", host: "proxy.test", port: 1080, bypass: [] },
    };
    await offerDownload(tools(call as unknown as OfferTools["call"]), started, async () => context);
    expect(call.mock.calls[0]?.[2]).toMatchObject({ headers, proxy: context.proxy });
  });

  it("reads request context only after the browser download is held", async () => {
    const order: string[] = [];
    const readContext = vi.fn(async () => {
      order.push("context");
      return { headers: [{ name: "Cookie", value: "sid=secret" }], cookiePermission: true, proxy: undefined };
    });
    const held = tools(async () => made);
    held.pause.mockImplementation(async () => {
      order.push("pause");
    });

    await offerDownload(held, started, readContext);

    expect(order).toEqual(["pause", "context"]);
  });

  it("returns an unknown browser proxy to the browser without offering it to the engine", async () => {
    const call = vi.fn(async () => made);
    const held = tools(call as unknown as OfferTools["call"]);
    const readContext = vi.fn(async () => ({ headers: [], cookiePermission: true, proxy: "unknown" as const }));
    held.resume.mockRejectedValue(new Error("browser is closed"));

    await expect(offerDownload(held, started, readContext)).resolves.toBeNull();

    expect(held.pause).toHaveBeenCalledWith(started.id);
    expect(held.resume).toHaveBeenCalledWith(started.id);
    expect(call).not.toHaveBeenCalled();
  });

  it("sends nulls and empty words for what the browser does not know", async () => {
    const call = vi.fn(async () => made);
    for (const extra of [{}, { fileSize: 0, filename: "", referrer: "" }, { filename: "dir\\" }]) {
      await offerDownload(tools(call as unknown as OfferTools["call"]), { id: 1, url: "https://a.test/x", ...extra });
    }
    for (const sent of call.mock.calls as unknown as [string, string, Record<string, unknown>][]) {
      expect(sent[2]).toMatchObject({ page: "", size: null, name: null, private: false, link: "https://a.test/x" });
    }
  });
});

describe("AC2 the browser keeps its download when the engine cannot help", () => {
  it.each(["host.missing", "engine.not_started", "http.500", "capture.refused"])(
    "resumes the download at once after %s and opens nothing",
    async (code) => {
      const failing = tools(async () => {
        throw new BridgeError(code);
      });
      const before = Date.now();
      expect(await offerDownload(failing, started)).toBeNull();
      expect(Date.now() - before).toBeLessThan(1000);
      expect(failing.pause).toHaveBeenCalledTimes(1);
      expect(failing.resume).toHaveBeenCalledWith(7);
      expect(Object.keys(failing).sort()).toEqual(["call", "pause", "resume"]);
    },
  );

  it("does not fail when the browser cannot resume either", async () => {
    const failing = tools(async () => {
      throw new BridgeError("host.missing");
    });
    failing.resume.mockRejectedValue(new Error("gone"));
    expect(await offerDownload(failing, started)).toBeNull();
  });

  it("leaves a download that cannot be paused to the browser and asks nothing", async () => {
    const call = vi.fn();
    const done = tools(call as unknown as OfferTools["call"]);
    const readContext = vi.fn(async () => ({
      headers: [{ name: "Cookie", value: "sid=secret" }],
      cookiePermission: true,
      proxy: undefined,
    }));
    done.pause.mockRejectedValue(new Error("finished"));
    expect(await offerDownload(done, started, readContext)).toBeNull();
    expect(call).not.toHaveBeenCalled();
    expect(readContext).not.toHaveBeenCalled();
    expect(done.resume).not.toHaveBeenCalled();
  });
});
