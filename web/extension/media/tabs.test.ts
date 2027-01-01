import { describe, expect, it, vi } from "vitest";
import { PAGE_QUERY } from "../capture/menus.ts";
import {
  MEDIA_DRM_EVENT,
  MEDIA_SEEN_EVENT,
  TAB_MEDIA_QUERY,
  answerTabMediaQuery,
  createTabMedia,
  scanPageMedia,
  watchTabResponses,
} from "./tabs.ts";

const MB = 1024 * 1024;

describe("createTabMedia", () => {
  it("tracks responses and DRM state per tab and clears on navigation or close", () => {
    const tracker = createTabMedia();
    tracker.see(-1, { url: "https://a.test/ignored.mp4", type: "video/mp4", size: MB });
    tracker.markProtected(-1);
    expect(tracker.list(-1)).toEqual([]);

    tracker.see(5, { url: "https://a.test/movie.mp4", type: "video/mp4", size: 2 * MB });
    tracker.see(6, { url: "https://b.test/stream.m3u8", type: "application/vnd.apple.mpegurl" });
    tracker.markProtected(6);

    expect(tracker.list(5)).toEqual([
      { kind: "file", url: "https://a.test/movie.mp4", title: "movie.mp4", size: 2 * MB, protected: false },
    ]);
    expect(tracker.list(6)).toEqual([
      { kind: "hls", url: "https://b.test/stream.m3u8", title: "stream.m3u8", protected: true },
    ]);

    tracker.clear(5);
    expect(tracker.list(5)).toEqual([]);
    expect(tracker.list(6)).toHaveLength(1);
  });

  it("answers tab-media, seen, and drm runtime messages and ignores unrelated messages", () => {
    const tracker = createTabMedia();
    const respond = vi.fn();

    expect(tracker.answerMessage(null, 3, respond)).toBe(false);
    expect(tracker.answerMessage({ type: "other" }, 3, respond)).toBe(false);
    expect(tracker.answerMessage({ type: TAB_MEDIA_QUERY, tabId: "bad" }, 3, respond)).toBe(false);

    expect(tracker.answerMessage({
      type: MEDIA_SEEN_EVENT,
      items: [
        { url: "https://a.test/clip.mp4", type: "video/mp4", size: MB },
        { url: "https://a.test/hls/live.m3u8", type: "application/vnd.apple.mpegurl" },
        { url: 123, type: "video/mp4" },
        null,
      ],
    }, 3, respond)).toBe(true);
    expect(respond).toHaveBeenCalledWith({});

    expect(tracker.answerMessage({ type: MEDIA_DRM_EVENT }, 3, respond)).toBe(true);
    expect(tracker.answerMessage({ type: MEDIA_DRM_EVENT }, undefined, respond)).toBe(true);
    expect(tracker.answerMessage({ type: MEDIA_SEEN_EVENT, items: "bad" }, 3, respond)).toBe(true);
    expect(tracker.answerMessage({ type: MEDIA_SEEN_EVENT, items: [] }, undefined, respond)).toBe(true);

    respond.mockClear();
    expect(tracker.answerMessage({ type: TAB_MEDIA_QUERY, tabId: 3 }, undefined, respond)).toBe(true);
    expect(respond).toHaveBeenCalledWith({
      media: [
        { kind: "file", url: "https://a.test/clip.mp4", title: "clip.mp4", size: MB, protected: true },
        { kind: "hls", url: "https://a.test/hls/live.m3u8", title: "live.m3u8", protected: true },
      ],
    });
  });
});

describe("watchTabResponses", () => {
  it("records only valid tab responses with responseHeaders and no blocking", () => {
    let listener: ((details: { tabId?: number; url: string; responseHeaders?: { name: string; value?: string }[] }) => void) | undefined;
    const addListener = vi.fn((cb: typeof listener) => {
      listener = cb;
    });
    const tracker = createTabMedia();

    watchTabResponses({ onHeadersReceived: { addListener } }, tracker);
    expect(addListener.mock.calls[0]?.[2]).toEqual(["responseHeaders"]);

    listener?.({ tabId: -1, url: "https://a.test/bg.mp4", responseHeaders: [{ name: "content-type", value: "video/mp4" }] });
    listener?.({ url: "https://a.test/no-tab.mp4", responseHeaders: [{ name: "content-type", value: "video/mp4" }] });
    listener?.({
      tabId: 4,
      url: "https://a.test/video.mp4",
      responseHeaders: [
        { name: "Content-Type", value: "video/mp4" },
        { name: "Content-Length", value: String(3 * MB) },
      ],
    });

    expect(tracker.list(4)).toEqual([
      { kind: "file", url: "https://a.test/video.mp4", title: "video.mp4", size: 3 * MB, protected: false },
    ]);
  });
});

describe("scanPageMedia and answerTabMediaQuery", () => {
  it("extracts video height and audio flags from DOM media elements", () => {
    const found = scanPageMedia({
      querySelectorAll: () => [
        { localName: "video", currentSrc: "https://a.test/film.mp4", videoHeight: 1080 },
        { localName: "video", src: "https://a.test/trailer.mp4", videoHeight: 0 },
        { localName: "audio", src: "https://a.test/track" },
        { localName: "source", src: "https://a.test/hls/live.m3u8", type: "application/vnd.apple.mpegurl" },
        { localName: "source", src: "https://a.test/voice", type: "audio/ogg" },
        { localName: "video", src: "blob:https://a.test/ignore" },
        { localName: "video" },
      ],
    });

    expect(found).toEqual([
      { kind: "file", url: "https://a.test/film.mp4", title: "film.mp4", height: 1080, protected: false },
      { kind: "file", url: "https://a.test/trailer.mp4", title: "trailer.mp4", protected: false },
      { kind: "file", url: "https://a.test/track", title: "track", protected: false, audio: true },
      { kind: "hls", url: "https://a.test/hls/live.m3u8", title: "live.m3u8", protected: false },
      { kind: "file", url: "https://a.test/voice", title: "voice", protected: false, audio: true },
    ]);
  });

  it("answers only media page queries", () => {
    const doc = {
      querySelectorAll: () => [{ localName: "audio", src: "https://a.test/score.flac" }],
    } as unknown as Document;

    expect(answerTabMediaQuery(null, doc)).toBeUndefined();
    expect(answerTabMediaQuery({ type: PAGE_QUERY, what: "images" }, doc)).toBeUndefined();
    expect(answerTabMediaQuery({ type: PAGE_QUERY, what: "media" }, doc)).toEqual({
      media: [{ kind: "file", url: "https://a.test/score.flac", title: "score.flac", protected: false, audio: true }],
    });
  });
});
