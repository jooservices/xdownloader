import { describe, expect, it } from "vitest";
import { classify, group, type Media } from "./detect.ts";

const MB = 1024 * 1024;

function file(url: string, extra: Partial<Media> = {}): Media {
  return { kind: "file", url, title: "t", protected: false, ...extra };
}

describe("classify", () => {
  it("finds a plain video by its type", () => {
    expect(classify({ url: "https://a.test/v/clip%20one.mp4?x=1", type: "video/mp4; codecs=avc1", size: MB })).toEqual({
      kind: "file",
      url: "https://a.test/v/clip%20one.mp4?x=1",
      title: "clip one.mp4",
      size: MB,
      protected: false,
    });
  });

  it("finds sound and leaves size out when it is unknown", () => {
    expect(classify({ url: "https://a.test/s.mp3", type: "AUDIO/MPEG" })).toEqual({
      kind: "file",
      url: "https://a.test/s.mp3",
      title: "s.mp3",
      protected: false,
    });
  });

  it("leaves out anything smaller than 100 KB, keeps exactly 100 KB", () => {
    expect(classify({ url: "https://a.test/s.mp4", type: "video/mp4", size: 100 * 1024 - 1 })).toBeNull();
    expect(classify({ url: "https://a.test/s.mp4", type: "video/mp4", size: 100 * 1024 })).not.toBeNull();
  });

  it("finds a playlist by type or by extension, whatever its size", () => {
    expect(classify({ url: "https://a.test/i", type: "application/vnd.apple.mpegurl", size: 10 })?.kind).toBe("hls");
    expect(classify({ url: "https://a.test/i.m3u8?t=1", type: "text/plain" })?.kind).toBe("hls");
    expect(classify({ url: "https://a.test/i", type: "application/dash+xml", size: 10 })?.kind).toBe("dash");
    expect(classify({ url: "https://a.test/i.MPD", type: "" })?.kind).toBe("dash");
  });

  it("does not list parts of a stream", () => {
    expect(classify({ url: "https://a.test/s1.ts", type: "video/mp2t", size: MB })).toBeNull();
    expect(classify({ url: "https://a.test/s1.ts", type: "application/octet-stream" })).toBeNull();
    expect(classify({ url: "https://a.test/s1.m4s", type: "video/mp4", size: MB })).toBeNull();
  });

  it("ignores other answers and addresses that are not http", () => {
    expect(classify({ url: "https://a.test/p.html", type: "text/html" })).toBeNull();
    expect(classify({ url: "blob:https://a.test/1", type: "video/mp4" })).toBeNull();
    expect(classify({ url: "not a url", type: "video/mp4" })).toBeNull();
  });

  it("builds a title from the host when the path is empty, and survives bad escapes", () => {
    expect(classify({ url: "https://a.test/", type: "application/dash+xml" })?.title).toBe("a.test");
    expect(classify({ url: "https://a.test/%E0%A4%A.mp4", type: "video/mp4" })?.title).toBe("%E0%A4%A.mp4");
  });
});

describe("group", () => {
  it("makes the same address one entry, with the biggest size", () => {
    const out = group([file("https://a.test/v.mp4#a", { size: 5 }), file("https://a.test/v.mp4#b", { size: 9 }), file("https://a.test/v.mp4", {})]);
    expect(out).toHaveLength(1);
    expect(out[0]?.size).toBe(9);
  });

  it("keeps the first size when a later one is smaller or unknown", () => {
    expect(group([file("https://a.test/v.mp4", { size: 9 }), file("https://a.test/v.mp4", { size: 5 })])[0]?.size).toBe(9);
    expect(group([file("https://a.test/v.mp4", { size: 9 }), file("https://a.test/v.mp4")])[0]?.size).toBe(9);
  });

  it("drops files and variant playlists that live under a playlist", () => {
    const master: Media = { kind: "hls", url: "https://a.test/h/master.m3u8", title: "m", protected: false };
    const variant: Media = { kind: "hls", url: "https://a.test/h/720/i.m3u8", title: "v", protected: false };
    const part = file("https://a.test/h/720/all.mp4");
    const other = file("https://b.test/o.mp4");
    expect(group([part, variant, master, other])).toEqual([master, other]);
  });

  it("keeps two playlists of the same folder and a dash stream beside a file", () => {
    const a: Media = { kind: "dash", url: "https://a.test/x.mpd", title: "a", protected: false };
    const b: Media = { kind: "dash", url: "https://a.test/y.mpd", title: "b", protected: false };
    expect(group([a, b])).toEqual([a, b]);
    expect(group([a, file("https://a.test/sub/other.mp4")])).toEqual([a]);
    expect(group([a, file("https://z.test/other.mp4")])).toHaveLength(2);
  });
});
