import type { Found, NewDownload, Resolution, ResolutionResult } from "@xdownloader/data";

export type Want = NonNullable<NewDownload["media"]>;
export type Language = "vi" | "en";
export type MediaItem = Found & { kind: "media" };
export type Segment = { from: number; to: number } | null;

const BYTE_UNIT = { limit: 0, scale: 1, label: "B" } as const;
const UNITS = [
  { limit: 1_000_000_000, scale: 1_000_000_000, label: "GB" },
  { limit: 1_000_000, scale: 1_000_000, label: "MB" },
  { limit: 1_000, scale: 1_000, label: "KB" },
  BYTE_UNIT,
] as const;

export function mediaItems(items: Found[]): MediaItem[] {
  return items.filter((item): item is MediaItem => item.kind === "media").sort((left, right) =>
    (right.height ?? 0) - (left.height ?? 0) || (right.fps ?? 0) - (left.fps ?? 0) || (right.size ?? 0) - (left.size ?? 0));
}

function defaultItem(items: MediaItem[]): MediaItem | undefined {
  return items.find((item) => item.height === 1080) ?? items[0];
}

function firstOrNull(values: string[]): string | null {
  return values[0] ?? null;
}

function subtitleDefault(item: MediaItem | undefined): string | null {
  if (item === undefined) return null;
  return item.subtitles.includes("vi") ? "vi" : firstOrNull(item.subtitles);
}

export function defaultWant(items: MediaItem[]): Want {
  const preferred = defaultItem(items);
  return {
    height: preferred?.height ?? null,
    codec: preferred?.codec ?? null,
    audio_only: false,
    audio_language: preferred === undefined ? null : firstOrNull(preferred.audio),
    subtitle_language: subtitleDefault(preferred),
    container: "mp4",
    from: null,
    to: null,
    cover: true,
    skip_sponsors: false,
    whole_playlist: false,
  };
}

function savedItem(saved: Want, items: MediaItem[]): MediaItem | undefined {
  return items.find((item) => item.height === saved.height && item.codec === saved.codec)
    ?? items.find((item) => item.height === 1080)
    ?? items[0];
}

function languageChoice(saved: string | null, available: string[], fallback: string | null): string | null {
  if (saved === null) return null;
  return available.includes(saved) ? saved : fallback;
}

export function savedWant(saved: Want | null | undefined, items: MediaItem[]): Want {
  const fallback = defaultWant(items);
  if (saved == null) return fallback;
  const found = savedItem(saved, items);
  return {
    ...fallback,
    ...saved,
    height: found?.height ?? fallback.height,
    codec: found?.codec ?? fallback.codec,
    audio_language: languageChoice(saved.audio_language, found?.audio ?? [], fallback.audio_language),
    subtitle_language: languageChoice(saved.subtitle_language, found?.subtitles ?? [], fallback.subtitle_language),
  };
}

export function clock(seconds: number): string {
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const rest = seconds % 60;
  const minuteText = String(minutes).padStart(2, "0");
  const secondText = String(rest).padStart(2, "0");
  return hours > 0 ? `${String(hours).padStart(2, "0")}:${minuteText}:${secondText}` : `${minuteText}:${secondText}`;
}

function readClock(value: string): number | undefined {
  const match = /^(?:(\d+):)?([0-5]?\d):([0-5]\d)$/.exec(value.trim());
  if (match === null) return undefined;
  return Number(match[1] ?? 0) * 3600 + Number(match[2]) * 60 + Number(match[3]);
}

export function readSegment(value: string): Segment | undefined {
  if (value.trim() === "") return null;
  const parts = value.split("-");
  if (parts.length !== 2) return undefined;
  const from = readClock(parts[0]!);
  const to = readClock(parts[1]!);
  return from === undefined || to === undefined || to <= from ? undefined : { from, to };
}

function unitFor(size: number) {
  return UNITS.find((unit) => size >= unit.limit) ?? BYTE_UNIT;
}

function fractionDigits(amount: number, scale: number): number {
  return scale > 1 && amount < 10 && !Number.isInteger(amount) ? 1 : 0;
}

export function sizeText(size: number | null, language: Language, unknown: string): string {
  if (size === null) return unknown;
  const unit = unitFor(size);
  const amount = size / unit.scale;
  const digits = fractionDigits(amount, unit.scale);
  return `${new Intl.NumberFormat(language === "vi" ? "vi-VN" : "en-US", { maximumFractionDigits: digits, minimumFractionDigits: digits }).format(amount)} ${unit.label}`;
}

export function audioEstimate(seconds: number | null, language: Language, about: string, unknown: string): string {
  return seconds === null ? unknown : `${about} ${sizeText(seconds * 24_000, language, unknown)}`;
}

export function codecText(codec: string | null): string {
  if (codec === null || codec === "") return "";
  const known: Record<string, string> = { h264: "H.264", av1: "AV1", vp9: "VP9", hevc: "HEVC" };
  return known[codec.toLowerCase()] ?? codec.toUpperCase();
}

function qualityLabel(item: MediaItem, language: Language, word: string): string {
  if (item.height === null) return word;
  return item.fps === null ? `${item.height}p` : `${item.height}p ${item.fps}fps`;
}

export function qualityText(item: MediaItem, language: Language, words: { quality: string; unknownSize: string }): { title: string; details: string } {
  const details = [codecText(item.codec), sizeText(item.size, language, words.unknownSize)].filter(Boolean).join(" · ");
  return { title: qualityLabel(item, language, words.quality), details };
}

export function durationText(seconds: number | null): string {
  return seconds === null ? "" : clock(seconds);
}

export function segmentValue(want: Want): string {
  return want.from === null || want.to === null ? "" : `${clock(want.from)} - ${clock(want.to)}`;
}

export function visualFailure(code: string, language: Language, audioOnly: boolean): string {
  const kind = audioOnly ? "âm thanh" : "video";
  const englishKind = audioOnly ? "audio" : "video";
  return language === "vi" ? `Không tải được ${kind}. Mã lỗi: ${code}` : `Could not download the ${englishKind}. Error code: ${code}`;
}

export function mediaWant(want: Want, selected: MediaItem, segment: Segment): Want {
  return {
    ...want,
    height: want.audio_only ? null : selected.height,
    codec: want.audio_only ? null : selected.codec,
    from: segment === null ? null : segment.from,
    to: segment === null ? null : segment.to,
  };
}

export function selectedItem(items: MediaItem[], want: Want): MediaItem | undefined {
  return items.find((item) => item.height === want.height && item.codec === want.codec) ?? items[0];
}

export function canDownload(result: ResolutionResult, selected: MediaItem | undefined, offline: boolean, busy: boolean, segment: Segment | undefined): boolean {
  return result.state === "ready" && result.resolution.state === "done" && selected !== undefined && !offline && !busy && segment !== undefined;
}

export function titleOf(resolution: Resolution, selected: MediaItem | undefined, fallback: string): string {
  return resolution.title ?? selected?.name ?? fallback;
}
