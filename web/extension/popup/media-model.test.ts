import { describe, expect, it } from "vitest";
import {
  formatMediaSize,
  hasMediaStreamsCapability,
  isAudioMedia,
  mediaMeta,
  mediaRowState,
  mergeTabMedia,
  videoQualityUrl,
  type PopupMediaItem,
} from "./media-model.ts";

function item(extra: Partial<PopupMediaItem> = {}): PopupMediaItem {
  return {
    kind: "file",
    url: "https://media.xiph.org/tears.mp4",
    title: "Tears of Steel",
    protected: false,
    ...extra,
  };
}

describe("formatMediaSize", () => {
  it("formats bytes using base-1000 units and locale decimals", () => {
    expect(formatMediaSize(500, "vi")).toBe("500 B");
    expect(formatMediaSize(512_000, "vi")).toBe("512 KB");
    expect(formatMediaSize(738_000_000, "vi")).toBe("738 MB");
    expect(formatMediaSize(1_500_000_000, "vi")).toBe("1,5 GB");
    expect(formatMediaSize(1_500_000_000, "en")).toBe("1.5 GB");
  });
});

describe("isAudioMedia and mediaMeta", () => {
  it("identifies audio by flag, file extension or URL path", () => {
    expect(isAudioMedia(item({ audio: true }))).toBe(true);
    expect(isAudioMedia(item({ title: "score.flac", url: "https://a.test/download" }))).toBe(true);
    expect(isAudioMedia(item({ title: "Track 1", url: "https://a.test/audio/song.mp3?token=1" }))).toBe(true);
    expect(isAudioMedia(item({ title: "Track 1", url: "not-a-url" }))).toBe(false);
    expect(isAudioMedia(item({ kind: "hls", title: "live.mp3", audio: true }))).toBe(false);
    expect(isAudioMedia(item({ title: "Tears of Steel", url: "https://a.test/film.mp4" }))).toBe(false);
  });

  it("formats quality, kind, and size where known", () => {
    expect(mediaMeta(item({ height: 1080, size: 738_000_000 }), "vi")).toBe("1080p · 738 MB");
    expect(mediaMeta(item({ height: 720, size: 41_000_000 }), "en")).toBe("720p · 41 MB");
    expect(mediaMeta(item({ title: "score.flac", url: "https://a.test/score.flac", size: 212_000_000 }), "vi")).toBe("212 MB");
    expect(mediaMeta(item({ title: "score.flac", url: "https://a.test/score.flac" }), "vi")).toBe("Âm thanh");
    expect(mediaMeta(item({ title: "score.flac", url: "https://a.test/score.flac" }), "en")).toBe("Audio");
    expect(mediaMeta(item({ kind: "hls" }), "vi")).toBe("HLS");
    expect(mediaMeta(item({ kind: "dash", size: 50_000_000 }), "en")).toBe("DASH · 50 MB");
    expect(mediaMeta(item({ size: 12_000_000 }), "vi")).toBe("Video · 12 MB");
    expect(mediaMeta(item(), "en")).toBe("Video");
  });
});

describe("mediaRowState", () => {
  it("reports protected media without a download button", () => {
    expect(mediaRowState(item({ protected: true }), true, "vi")).toEqual({
      kind: "note",
      text: "Video có bảo vệ, không tải được",
    });
    expect(mediaRowState(item({ protected: true }), true, "en")).toEqual({
      kind: "note",
      text: "Protected video, cannot be downloaded",
    });
  });

  it("disables HLS/DASH download with an unsupported note when media.streams is absent", () => {
    expect(mediaRowState(item({ kind: "hls" }), false, "vi")).toEqual({
      kind: "note",
      text: "Chưa hỗ trợ loại video này",
    });
    expect(mediaRowState(item({ kind: "dash" }), false, "en")).toEqual({
      kind: "note",
      text: "This video type is not supported yet",
    });
    expect(mediaRowState(item({ kind: "hls" }), true, "vi")).toEqual({ kind: "download" });
    expect(mediaRowState(item({ kind: "dash" }), null, "vi")).toEqual({ kind: "download" });
    expect(mediaRowState(item({ kind: "file" }), false, "vi")).toEqual({ kind: "download" });
  });
});

describe("mergeTabMedia, videoQualityUrl, and hasMediaStreamsCapability", () => {
  it("merges background and DOM media keeping size, height, audio, and protected metadata", () => {
    const bg: PopupMediaItem[] = [
      item({ url: "https://a.test/film.mp4", title: "film.mp4", size: 738_000_000 }),
      item({ url: "https://a.test/score.flac", title: "score.flac", size: 212_000_000 }),
    ];
    const dom: PopupMediaItem[] = [
      item({ url: "https://a.test/film.mp4#t=5", title: "film.mp4", height: 1080, protected: true }),
      item({ url: "https://a.test/score.flac", title: "score.flac", audio: true }),
      item({ url: "https://a.test/new.mp4", title: "new.mp4", height: 720 }),
    ];

    expect(mergeTabMedia(bg, dom)).toEqual([
      { kind: "file", url: "https://a.test/film.mp4", title: "film.mp4", size: 738_000_000, height: 1080, protected: true },
      { kind: "file", url: "https://a.test/score.flac", title: "score.flac", size: 212_000_000, protected: false, audio: true },
      { kind: "file", url: "https://a.test/new.mp4", title: "new.mp4", height: 720, protected: false },
    ]);
  });

  it("preserves existing height when later entry lacks height and omits size when both lack size", () => {
    const merged = mergeTabMedia(
      [item({ url: "https://a.test/v.mp4", height: 1080 }), item({ url: "https://a.test/nosize.mp4" })],
      [item({ url: "https://a.test/v.mp4", size: 1000 }), item({ url: "https://a.test/nosize.mp4", height: 480 })],
    );
    expect(merged[0]?.height).toBe(1080);
    expect(merged[0]?.size).toBe(1000);
    expect(merged[1]?.size).toBeUndefined();
    expect(merged[1]?.height).toBe(480);
  });

  it("builds V26 quality picker URLs and parses capabilities responses", () => {
    expect(videoQualityUrl("res_1/2", "http://127.0.0.1:17480")).toBe("http://127.0.0.1:17480/downloads/add/quality?id=res_1%2F2");
    expect(videoQualityUrl("res_1", undefined)).toBe("http://127.0.0.1:17480/downloads/add/quality?id=res_1");

    expect(hasMediaStreamsCapability({ capabilities: ["system.open", "media.streams"] })).toBe(true);
    expect(hasMediaStreamsCapability({ capabilities: ["system.open"] })).toBe(false);
    expect(hasMediaStreamsCapability({ capabilities: "bad" })).toBeNull();
    expect(hasMediaStreamsCapability(null)).toBeNull();
  });
});
