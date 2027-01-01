import { expect, test } from "vitest";
import type { Found, Resolution, ResolutionResult } from "../data/resolutions.ts";
import {
  audioEstimate,
  canDownload,
  clock,
  codecText,
  defaultWant,
  durationText,
  mediaItems,
  mediaWant,
  qualityText,
  readSegment,
  savedWant,
  segmentValue,
  selectedItem,
  sizeText,
  titleOf,
  visualFailure,
  type MediaItem,
} from "../views/add/video-quality-model.ts";

function item(overrides: Partial<MediaItem> = {}): MediaItem {
  return {
    name: "clip.mp4",
    link: "https://media.example.test/clip/1080",
    size: 642_000_000,
    kind: "media",
    version: null,
    platform: null,
    fits: true,
    checksum: false,
    height: 1080,
    codec: "h264",
    language: null,
    fps: 60,
    seconds: 596,
    author: "Publisher",
    audio: ["en", "vi"],
    subtitles: ["vi", "en"],
    index: null,
    reason: null,
    released_at: null,
    prerelease: false,
    memory_bytes: null,
    ...overrides,
  };
}

function resolution(overrides: Partial<Resolution> = {}): Resolution {
  return { id: "res_1", state: "done", title: "Video", page_url: null, items: [item()], failure: null, ...overrides };
}

const WORDS = { quality: "Quality", unknownSize: "Size unknown" };

test("media choices are filtered and sorted by height, frame rate, then size", () => {
  const choices = mediaItems([
    item({ name: "low", height: 480, fps: 30, size: 1 }),
    { ...item({ name: "image" }), kind: "image" },
    item({ name: "fast", height: 720, fps: 60, size: 1 }),
    item({ name: "large", height: 720, fps: 30, size: 2 }),
    item({ name: "small", height: 720, fps: 30, size: 1 }),
    item({ name: "unknown", height: null, fps: null, size: null }),
    item({ name: "unknown-tie", height: null, fps: null, size: null }),
    item({ name: "exact-tie", height: 480, fps: 30, size: 1 }),
  ] as Found[]);
  expect(choices.map((choice) => choice.name)).toEqual(["fast", "large", "small", "low", "exact-tie", "unknown", "unknown-tie"]);
});

test("default choices prefer 1080p, Vietnamese subtitles, and the first available audio language", () => {
  expect(defaultWant([item(), item({ height: 2160, name: "higher" })])).toMatchObject({ height: 1080, codec: "h264", audio_language: "en", subtitle_language: "vi", container: "mp4" });
  expect(defaultWant([item({ height: 720, audio: [], subtitles: ["en"] })])).toMatchObject({ height: 720, audio_language: null, subtitle_language: "en" });
  expect(defaultWant([item({ height: 720, audio: [], subtitles: [] })])).toMatchObject({ height: 720, audio_language: null, subtitle_language: null });
  expect(defaultWant([])).toMatchObject({ height: null, codec: null, audio_language: null, subtitle_language: null });
});

test("saved choices retain supported and null languages, and replace unavailable media options with a fallback", () => {
  const options = [item(), item({ height: 720, codec: "av1", audio: ["fr"], subtitles: ["fr"] })];
  const previous = defaultWant(options);
  expect(savedWant(null, options)).toEqual(previous);
  expect(savedWant(undefined, options)).toEqual(previous);
  expect(savedWant({ ...previous, height: 720, codec: "av1", audio_language: "fr", subtitle_language: "fr" }, options)).toMatchObject({ height: 720, codec: "av1", audio_language: "fr", subtitle_language: "fr" });
  expect(savedWant({ ...previous, height: 999, codec: "bad", audio_language: "de", subtitle_language: "de" }, options)).toMatchObject({ height: 1080, codec: "h264", audio_language: "en", subtitle_language: "vi" });
  expect(savedWant({ ...previous, audio_language: null, subtitle_language: null }, options)).toMatchObject({ audio_language: null, subtitle_language: null });
  expect(savedWant({ ...previous, height: 999, codec: "bad" }, [item({ height: 720 })])).toMatchObject({ height: 720, codec: "h264" });
  expect(savedWant(previous, [])).toMatchObject({ height: null, codec: null, audio_language: null, subtitle_language: null });
  expect(savedWant({ ...previous, height: null, codec: null }, [item(), item({ height: null, codec: null })])).toMatchObject({ height: 1080, codec: "h264" });
});

test("clock and segment text accept seconds and hours while rejecting incomplete or reversed intervals", () => {
  expect(clock(596)).toBe("09:56");
  expect(clock(3661)).toBe("01:01:01");
  expect(readSegment("  ")).toBeNull();
  expect(readSegment("00:10 - 01:20")).toEqual({ from: 10, to: 80 });
  expect(readSegment("01:00:10 - 01:01:20")).toEqual({ from: 3610, to: 3680 });
  expect(readSegment("00:10")).toBeUndefined();
  expect(readSegment("xx - 01:20")).toBeUndefined();
  expect(readSegment("00:10 - xx")).toBeUndefined();
  expect(readSegment("00:20 - 00:10")).toBeUndefined();
});

test("sizes use decimal byte units, locale punctuation, and the unknown-size label", () => {
  expect(sizeText(null, "vi", "Chưa rõ")).toBe("Chưa rõ");
  expect(sizeText(1_900_000_000, "vi", "x")).toBe("1,9 GB");
  expect(sizeText(1_500_000, "en", "x")).toBe("1.5 MB");
  expect(sizeText(642_000_000, "en", "x")).toBe("642 MB");
  expect(sizeText(1_500, "en", "x")).toBe("1.5 KB");
  expect(sizeText(32, "en", "x")).toBe("32 B");
  expect(sizeText(-1, "en", "x")).toBe("-1 B");
});

test("audio estimates and codec labels handle missing, known, and unknown values", () => {
  expect(audioEstimate(null, "vi", "khoảng", "Chưa rõ")).toBe("Chưa rõ");
  expect(audioEstimate(596, "vi", "khoảng", "Chưa rõ")).toBe("khoảng 14 MB");
  expect(codecText(null)).toBe("");
  expect(codecText("")).toBe("");
  expect(codecText("h264")).toBe("H.264");
  expect(codecText("custom")).toBe("CUSTOM");
  expect(qualityText(item({ height: null, codec: null, size: null }), "en", WORDS)).toEqual({ title: "Quality", details: "Size unknown" });
  expect(qualityText(item({ fps: null, codec: "vp9" }), "en", WORDS).title).toBe("1080p");
});

test("duration, segment, failure, title, and MediaWant mapping keep the contract values", () => {
  const selected = item();
  const want = defaultWant([selected]);
  expect(durationText(null)).toBe("");
  expect(durationText(596)).toBe("09:56");
  expect(segmentValue({ ...want, from: null, to: null })).toBe("");
  expect(segmentValue({ ...want, from: 10, to: 80 })).toBe("00:10 - 01:20");
  expect(visualFailure("link.invalid", "vi", false)).toContain("video");
  expect(visualFailure("link.invalid", "vi", true)).toContain("âm thanh");
  expect(visualFailure("link.invalid", "en", false)).toContain("video");
  expect(visualFailure("link.invalid", "en", true)).toContain("audio");
  expect(titleOf(resolution(), selected, "Fallback")).toBe("Video");
  expect(titleOf(resolution({ title: null }), selected, "Fallback")).toBe("clip.mp4");
  expect(titleOf(resolution({ title: null }), undefined, "Fallback")).toBe("Fallback");
  expect(mediaWant(want, selected, null)).toMatchObject({ height: 1080, codec: "h264", from: null, to: null });
  expect(mediaWant({ ...want, audio_only: true }, selected, { from: 10, to: 80 })).toMatchObject({ height: null, codec: null, from: 10, to: 80 });
});

test("selection and download readiness handle each unavailable state", () => {
  const selected = item();
  const want = defaultWant([selected]);
  expect(selectedItem([selected], want)).toBe(selected);
  expect(selectedItem([item({ height: 720 })], want)?.height).toBe(720);
  expect(selectedItem([], want)).toBeUndefined();
  const ready: ResolutionResult = { state: "ready", resolution: resolution() };
  expect(canDownload(ready, selected, false, false, null)).toBe(true);
  expect(canDownload({ state: "loading" }, selected, false, false, null)).toBe(false);
  expect(canDownload({ state: "failed", code: "engine.unreachable" }, selected, false, false, null)).toBe(false);
  expect(canDownload({ state: "ready", resolution: resolution({ state: "running" }) }, selected, false, false, null)).toBe(false);
  expect(canDownload(ready, undefined, false, false, null)).toBe(false);
  expect(canDownload(ready, selected, true, false, null)).toBe(false);
  expect(canDownload(ready, selected, false, true, null)).toBe(false);
  expect(canDownload(ready, selected, false, false, undefined)).toBe(false);
});
