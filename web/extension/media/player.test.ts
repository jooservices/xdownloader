import { describe, expect, it, vi } from "vitest";
import { BridgeError } from "../bridge/port.ts";
import { DEFAULT_POLICY, type CapturePolicy } from "../capture/policy.ts";
import type { Media } from "./detect.ts";
import {
  PLAYER_DOWNLOAD_COMMAND,
  PLAYER_HIDE_COMMAND,
  PLAYER_OPEN_APP_COMMAND,
  PLAYER_STATE_QUERY,
  answerPlayerMessage,
  hiddenSitesAfterAdding,
  pickVideoMedia,
  type PlayerHostTools,
} from "./player.ts";

function makePolicy(overrides: Partial<CapturePolicy> = {}): CapturePolicy {
  return { ...DEFAULT_POLICY, ...overrides };
}

function makeTools(overrides: Partial<PlayerHostTools> = {}): PlayerHostTools {
  let policy = makePolicy();
  const routes: Record<string, (body?: unknown) => unknown> = {
    "GET /capture-policy": () => policy,
    "GET /capabilities": () => ({ capabilities: ["system.open", "media.streams"] }),
    "GET /health": () => ({ status: "ok" }),
    "PATCH /capture-policy": (body) => {
      policy = { ...policy, ...(body as Partial<CapturePolicy>), revision: policy.revision + 1 };
      return policy;
    },
    "POST /captures": () => ({ id: "cap_1", state: "waiting", download_id: "dl_1", reason: null }),
    "POST /resolutions": () => ({ id: "res_77", state: "running", title: null, items: [], failure: null }),
  };
  return {
    call: vi.fn(async (method: string, path: string, body?: unknown) => {
      const handler = routes[`${method} ${path}`];
      if (handler === undefined) throw new Error(`unexpected ${method} ${path}`);
      return handler(body);
    }),
    policy: vi.fn(async () => policy),
    applyPolicy: vi.fn(async (next: CapturePolicy) => {
      policy = next;
      return true;
    }),
    tabMedia: vi.fn(() => []),
    headersFor: vi.fn(async () => [{ name: "Referer", value: "https://download.blender.org/" }]),
    captureKey: vi.fn(async () => "sha256-key"),
    engineOrigin: vi.fn(() => "http://127.0.0.1:17480"),
    openTab: vi.fn(async () => ({ id: 2 })),
    ...overrides,
  };
}

function ask(
  message: unknown,
  sender: { tab?: { id?: number; url?: string; incognito?: boolean } },
  tools: PlayerHostTools,
): Promise<unknown> {
  return new Promise((resolve) => {
    const handled = answerPlayerMessage(message, sender, tools, resolve);
    expect(handled).toBe(true);
  });
}

describe("player button helpers and host messaging", () => {
  it("adds a normalized site to hidden_button_sites without duplicating an existing rule", () => {
    const p1 = makePolicy({ hidden_button_sites: [] });
    expect(hiddenSitesAfterAdding(p1, "https://Download.Blender.org/demo/")).toEqual(["download.blender.org"]);

    const p2 = makePolicy({ hidden_button_sites: ["blender.org"] });
    expect(hiddenSitesAfterAdding(p2, "https://download.blender.org/demo/")).toEqual(["blender.org"]);
    expect(hiddenSitesAfterAdding(p2, "")).toEqual(["blender.org"]);
  });

  it("matches a video element by http src, source child, or tab stream fallback for blob MSE players", () => {
    const stream: Media = {
      kind: "hls",
      url: "https://download.blender.org/hls/master.m3u8",
      title: "master.m3u8",
      protected: false,
    };
    const file: Media = {
      kind: "file",
      url: "https://download.blender.org/demo/bbb.mp4",
      title: "Big Buck Bunny",
      height: 1080,
      size: 120_000_000,
      protected: false,
    };
    const audio = {
      kind: "file" as const,
      url: "https://download.blender.org/demo/score.flac",
      title: "score.flac",
      protected: false,
      audio: true,
    };

    // Direct match in tab media keeps size/title metadata
    expect(
      pickVideoMedia({ src: "https://download.blender.org/demo/bbb.mp4#t=5", videoHeight: 1080 }, [file, stream]),
    ).toEqual(file);

    // Direct http video not yet in tab media gets classified and keeps DRM state from tab
    expect(
      pickVideoMedia({ currentSrc: "https://download.blender.org/demo/new.mp4", videoHeight: 720 }, [{ ...stream, protected: true }]),
    ).toEqual({
      kind: "file",
      url: "https://download.blender.org/demo/new.mp4",
      title: "new.mp4",
      height: 720,
      protected: true,
    });

    // Blob MSE video falls back to detected HLS/DASH stream, ignoring audio-only files
    expect(pickVideoMedia({ currentSrc: "blob:https://download.blender.org/123" }, [audio, stream])).toEqual(stream);

    // Fallback to video file when no stream exists
    expect(pickVideoMedia({ currentSrc: "blob:https://download.blender.org/123" }, [audio, file])).toEqual(file);

    // Source child URL is used when video itself has no src
    expect(pickVideoMedia({ sources: [{ src: "https://download.blender.org/demo/alt.webm", type: "video/webm" }] }, [])).toEqual({
      kind: "file",
      url: "https://download.blender.org/demo/alt.webm",
      title: "alt.webm",
      protected: false,
    });

    // Audio-only tab media does not attach to a blob video
    expect(pickVideoMedia({ currentSrc: "blob:https://download.blender.org/123" }, [audio])).toBeNull();
    expect(pickVideoMedia({}, [])).toBeNull();
  });

  it("ignores unrelated messages", () => {
    const respond = vi.fn();
    expect(answerPlayerMessage({ type: "other" }, {}, makeTools(), respond)).toBe(false);
    expect(answerPlayerMessage(null, {}, makeTools(), respond)).toBe(false);
    expect(respond).not.toHaveBeenCalled();
  });

  it("answers state queries with online status, hidden flag, capabilities and tab media", async () => {
    const tabItem: Media = { kind: "file", url: "https://download.blender.org/bbb.mp4", title: "bbb.mp4", protected: false };
    const tools = makeTools({ tabMedia: vi.fn(() => [tabItem]) });
    const answer = await ask({ type: PLAYER_STATE_QUERY }, { tab: { id: 5, url: "https://download.blender.org/demo/" } }, tools);
    expect(answer).toMatchObject({
      online: true,
      hidden: false,
      hasStreams: true,
      media: [tabItem],
    });
    expect(tools.applyPolicy).toHaveBeenCalled();
  });

  it("reports offline and keeps cached hidden_button_sites when the engine does not answer", async () => {
    const cached = makePolicy({ hidden_button_sites: ["download.blender.org"], revision: 4 });
    const tools = makeTools({
      call: vi.fn(async () => {
        throw new BridgeError("engine.not_started");
      }),
      policy: vi.fn(async () => cached),
    });
    const answer = await ask({ type: PLAYER_STATE_QUERY }, { tab: { id: 5, url: "https://download.blender.org/demo/" } }, tools);
    expect(answer).toEqual({
      online: false,
      hidden: true,
      policy: cached,
      hasStreams: null,
      media: [],
    });
  });

  it("routes download commands through shared file/stream routing and validates media input", async () => {
    const tools = makeTools();
    const okFile = await ask(
      {
        type: PLAYER_DOWNLOAD_COMMAND,
        media: { kind: "file", url: "https://download.blender.org/bbb.mp4", title: "Big Buck Bunny", size: 500_000, protected: false },
      },
      { tab: { id: 5, url: "https://download.blender.org/demo/", incognito: false } },
      tools,
    );
    expect(okFile).toEqual({ ok: true });
    expect(tools.call).toHaveBeenCalledWith("POST", "/captures", expect.objectContaining({ link: "https://download.blender.org/bbb.mp4" }), expect.any(Array));

    const okStream = await ask(
      {
        type: PLAYER_DOWNLOAD_COMMAND,
        media: { kind: "hls", url: "https://download.blender.org/master.m3u8", title: "Stream", protected: false },
      },
      { tab: { id: 5, url: "https://download.blender.org/demo/", incognito: false } },
      tools,
    );
    expect(okStream).toEqual({ ok: true });
    expect(tools.openTab).toHaveBeenCalledWith("http://127.0.0.1:17480/downloads/add/quality?id=res_77");

    const invalid = await ask({ type: PLAYER_DOWNLOAD_COMMAND, media: { kind: "file", url: "javascript:alert(1)", title: "x", protected: false } }, {}, tools);
    expect(invalid).toEqual({ ok: false, offline: false, code: "media.invalid" });
  });

  it("patches hidden_button_sites via PATCH /capture-policy with If-Match and retries once on 412 revision.old", async () => {
    let attempts = 0;
    const base = makePolicy({ revision: 2 });
    const fresh = makePolicy({ revision: 3, hidden_button_sites: ["other.example"] });
    const saved = makePolicy({ revision: 4, hidden_button_sites: ["other.example", "download.blender.org"] });
    const tools = makeTools({
      call: vi.fn(async (method: string, path: string, body?: unknown, headers?: [string, string][]) => {
        if (method === "GET" && path === "/capture-policy") return attempts === 0 ? base : fresh;
        if (method === "PATCH" && path === "/capture-policy") {
          attempts += 1;
          if (attempts === 1) throw new BridgeError("revision.old");
          expect(headers).toEqual([["If-Match", '"3"']]);
          expect(body).toEqual({ hidden_button_sites: ["other.example", "download.blender.org"] });
          return saved;
        }
        throw new Error(`unexpected ${method} ${path}`);
      }),
    });

    const answer = await ask(
      { type: PLAYER_HIDE_COMMAND },
      { tab: { id: 5, url: "https://download.blender.org/demo/" } },
      tools,
    );
    expect(answer).toEqual({ ok: true, policy: saved });
    expect(tools.applyPolicy).toHaveBeenCalledWith(saved);
  });

  it("opens the engine app page on PLAYER_OPEN_APP_COMMAND", async () => {
    const tools = makeTools();
    const ok = await ask({ type: PLAYER_OPEN_APP_COMMAND }, {}, tools);
    expect(ok).toEqual({ ok: true });
    expect(tools.openTab).toHaveBeenCalledWith("http://127.0.0.1:17480/");

    const offlineTools = makeTools({
      call: vi.fn(async () => {
        throw new BridgeError("engine.not_started");
      }),
    });
    const fail = await ask({ type: PLAYER_OPEN_APP_COMMAND }, {}, offlineTools);
    expect(fail).toEqual({ ok: false });

    const fallbackOriginTools = makeTools({ engineOrigin: vi.fn(() => undefined) });
    expect(await ask({ type: PLAYER_OPEN_APP_COMMAND }, {}, fallbackOriginTools)).toEqual({ ok: true });
    expect(fallbackOriginTools.openTab).toHaveBeenCalledWith("http://127.0.0.1:17480/");
  });

  it("handles edge cases for video candidates, media parsing, policy failures, and hide errors", async () => {
    // Malformed URL, empty source, source without type, and non-media classification
    expect(
      pickVideoMedia(
        {
          currentSrc: "not-a-valid-url",
          src: "https://download.blender.org/segment.ts",
          sources: [
            { src: "" },
            { src: "https://download.blender.org/clip.ts", type: "video/mp2t" },
            { src: "https://download.blender.org/clip.mp4" },
          ],
        },
        [],
      ),
    ).toEqual({
      kind: "file",
      url: "https://download.blender.org/clip.mp4",
      title: "clip.mp4",
      protected: false,
    });

    // Invalid media shapes rejected by parseMedia
    const tools = makeTools();
    for (const bad of [
      null,
      { kind: "other", url: "https://download.blender.org/a.mp4", title: "a", protected: false },
      { kind: "file", url: "https://download.blender.org/a.mp4", title: 123, protected: false },
      { kind: "file", url: "https://download.blender.org/a.mp4", title: "a", protected: "no" },
    ]) {
      expect(await ask({ type: PLAYER_DOWNLOAD_COMMAND, media: bad }, {}, tools)).toEqual({
        ok: false,
        offline: false,
        code: "media.invalid",
      });
    }

    // Valid media with height and download error paths (BridgeError + non-Error)
    const failingTools = makeTools({
      call: vi.fn(async () => {
        throw new BridgeError("engine.not_started");
      }),
    });
    expect(
      await ask(
        {
          type: PLAYER_DOWNLOAD_COMMAND,
          media: { kind: "dash", url: "https://download.blender.org/m.mpd", title: "m", height: 1080, protected: false },
        },
        {},
        failingTools,
      ),
    ).toEqual({ ok: false, offline: true, code: "engine.not_started" });

    const stringThrowTools = makeTools({
      call: vi.fn(async () => {
        throw "raw-failure";
      }),
    });
    expect(
      await ask(
        {
          type: PLAYER_DOWNLOAD_COMMAND,
          media: { kind: "file", url: "https://download.blender.org/a.mp4", title: "a", protected: false },
        },
        {},
        stringThrowTools,
      ),
    ).toEqual({ ok: false, offline: false, code: "unknown" });

    // State query with malformed policy response and href fallback when sender.tab is missing
    const malformedPolicyTools = makeTools({
      call: vi.fn(async (_method: string, path: string) =>
        path === "/capture-policy" ? { broken: true } : { capabilities: ["media.streams"] },
      ),
    });
    expect(await ask({ type: PLAYER_STATE_QUERY, href: "https://download.blender.org/demo/" }, {}, malformedPolicyTools)).toMatchObject({
      online: false,
      hidden: false,
      hasStreams: true,
      media: [],
    });

    // Hide errors: empty site, fallback rawSite, invalid patch reply, non-412 error, 412 with offline retry
    expect(await ask({ type: PLAYER_HIDE_COMMAND, site: 123 }, {}, tools)).toEqual({
      ok: false,
      offline: false,
      code: "site.invalid",
    });
    expect(await ask({ type: PLAYER_HIDE_COMMAND, site: "https://media.xiph.org/demo" }, {}, tools)).toMatchObject({ ok: true });

    const badPatchTools = makeTools({
      call: vi.fn(async (method: string, path: string) =>
        method === "PATCH" ? { bad: true } : makePolicy(),
      ),
    });
    expect(await ask({ type: PLAYER_HIDE_COMMAND, site: "download.blender.org" }, {}, badPatchTools)).toEqual({
      ok: false,
      offline: false,
      code: "capture.policy.invalid",
    });

    const nonStaleTools = makeTools({
      call: vi.fn(async (method: string) => {
        if (method === "GET") throw new BridgeError("engine.not_started");
        throw new BridgeError("engine.not_started");
      }),
    });
    expect(await ask({ type: PLAYER_HIDE_COMMAND, site: "download.blender.org" }, {}, nonStaleTools)).toEqual({
      ok: false,
      offline: true,
      code: "engine.not_started",
    });

    let getCount = 0;
    const failedRetryTools = makeTools({
      call: vi.fn(async (method: string) => {
        if (method === "GET") {
          getCount += 1;
          if (getCount === 1) return makePolicy();
          throw new BridgeError("engine.not_started");
        }
        throw new BridgeError("revision.old");
      }),
    });
    expect(await ask({ type: PLAYER_HIDE_COMMAND, site: "download.blender.org" }, {}, failedRetryTools)).toEqual({
      ok: false,
      offline: false,
      code: "revision.old",
    });
  });
});
