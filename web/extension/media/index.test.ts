import { describe, expect, it, vi } from "vitest";
import { createDetector, hookDrm, scanElements, toSeen, watchResponses } from "./index.ts";

const MB = 1024 * 1024;

type El = { localName: string; src?: string; currentSrc?: string; type?: string };
const doc = (els: El[]) => ({ querySelectorAll: () => els });

function play(page: ReturnType<typeof createDetector>, els: El[], answers: { url: string; type: string; size?: number }[]) {
  for (const a of answers) page.see(a);
  scanElements(doc(els), (s) => page.see(s));
  return page.list();
}

describe("AC1 each kind of page is found once", () => {
  it("an MP4 page", () => {
    const page = createDetector();
    const list = play(page, [{ localName: "video", currentSrc: "https://a.test/v.mp4", src: "https://a.test/v.mp4" }], [
      { url: "https://a.test/v.mp4", type: "video/mp4", size: 5 * MB },
      { url: "https://a.test/v.mp4", type: "video/mp4", size: 5 * MB },
    ]);
    expect(list).toHaveLength(1);
    expect(list[0]).toMatchObject({ kind: "file", protected: false });
  });

  it("an HLS page", () => {
    const page = createDetector();
    const list = play(page, [{ localName: "source", src: "https://a.test/h/i.m3u8", type: "application/x-mpegURL" }], [
      { url: "https://a.test/h/i.m3u8", type: "application/vnd.apple.mpegurl", size: 300 },
      { url: "https://a.test/h/s1.ts", type: "video/mp2t", size: MB },
      { url: "https://a.test/h/s2.ts", type: "video/mp2t", size: MB },
    ]);
    expect(list.map((m) => m.kind)).toEqual(["hls"]);
  });

  it("a DASH page", () => {
    const page = createDetector();
    const list = play(page, [], [
      { url: "https://a.test/d/m.mpd", type: "application/dash+xml", size: 900 },
      { url: "https://a.test/d/v1.m4s", type: "video/mp4", size: MB },
      { url: "https://a.test/d/a1.mp4", type: "audio/mp4", size: MB },
    ]);
    expect(list.map((m) => m.kind)).toEqual(["dash"]);
  });
});

describe("AC2 a protected stream", () => {
  it("is listed as protected after the page asks for a key system", () => {
    const original = vi.fn(() => "access");
    const nav = { requestMediaKeySystemAccess: original };
    const page = createDetector();
    hookDrm(nav, () => page.markProtected());
    expect(nav.requestMediaKeySystemAccess("com.widevine.alpha", [])).toBe("access");
    expect(original).toHaveBeenCalledWith("com.widevine.alpha", []);
    const list = play(page, [], [{ url: "https://a.test/d/m.mpd", type: "application/dash+xml" }]);
    expect(list).toHaveLength(1);
    expect(list[0]?.protected).toBe(true);
  });
});

describe("toSeen", () => {
  it("reads type and size from the headers, any case", () => {
    expect(toSeen({ url: "u", responseHeaders: [{ name: "Content-Type", value: "video/mp4" }, { name: "CONTENT-LENGTH", value: "42" }] })).toEqual({
      url: "u",
      type: "video/mp4",
      size: 42,
    });
  });

  it("takes the whole size from content-range of a part", () => {
    expect(toSeen({ url: "u", responseHeaders: [{ name: "content-range", value: "bytes 0-9/1000" }, { name: "content-length", value: "10" }] }).size).toBe(1000);
  });

  it("copes with no headers, headers without value and unusable numbers", () => {
    expect(toSeen({ url: "u" })).toEqual({ url: "u", type: "" });
    expect(toSeen({ url: "u", responseHeaders: [{ name: "content-type" }] })).toEqual({ url: "u", type: "" });
    expect(toSeen({ url: "u", responseHeaders: [{ name: "content-length", value: "abc" }] })).toEqual({ url: "u", type: "" });
    expect(toSeen({ url: "u", responseHeaders: [{ name: "content-range", value: "bytes 0-9/*" }, { name: "content-length", value: "7" }] }).size).toBe(7);
  });
});

describe("watchResponses", () => {
  it("only reads: no blocking, and passes what it sees", () => {
    let handler: ((d: { url: string; responseHeaders?: { name: string; value?: string }[] }) => void) | undefined;
    const addListener = vi.fn((cb: typeof handler) => {
      handler = cb;
    });
    const seen: unknown[] = [];
    watchResponses({ onHeadersReceived: { addListener } }, (s) => seen.push(s));
    expect(addListener.mock.calls[0]?.[2]).toEqual(["responseHeaders"]);
    handler?.({ url: "https://a.test/v.mp4", responseHeaders: [{ name: "content-type", value: "video/mp4" }] });
    expect(seen).toEqual([{ url: "https://a.test/v.mp4", type: "video/mp4" }]);
  });
});

describe("scanElements", () => {
  it("reads video, audio and source elements, skipping empty ones", () => {
    const seen: { url: string; type: string }[] = [];
    scanElements(
      doc([
        { localName: "video", currentSrc: "https://a.test/1.mp4" },
        { localName: "video", src: "https://a.test/2.mp4" },
        { localName: "audio", src: "https://a.test/3.mp3" },
        { localName: "source", src: "https://a.test/4.webm", type: "video/webm" },
        { localName: "video" },
      ]),
      (s) => seen.push(s),
    );
    expect(seen).toEqual([
      { url: "https://a.test/1.mp4", type: "video/*" },
      { url: "https://a.test/2.mp4", type: "video/*" },
      { url: "https://a.test/3.mp3", type: "audio/*" },
      { url: "https://a.test/4.webm", type: "video/webm" },
    ]);
  });
});
