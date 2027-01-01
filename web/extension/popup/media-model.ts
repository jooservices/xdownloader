import { ENGINE_ORIGIN } from "../capture/notice.ts";
import { group, type Media } from "../media/detect.ts";
import type { Language } from "./shared.tsx";

export type PopupMediaItem = Media & { audio?: boolean };

export type MediaRowState = { kind: "download" } | { kind: "note"; text: string };

const UNITS = ["B", "KB", "MB", "GB", "TB"];
const STEP = 1000;
const LOCALES: Record<Language, string> = { vi: "vi-VN", en: "en-US" };
const AUDIO_EXT = /\.(?:mp3|flac|wav|ogg|oga|opus|m4a|aac|wma|aiff|weba)$/i;

/** Formats bytes using decimal SI units (1 KB = 1000 B, 1 MB = 1,000,000 B). */
export function formatMediaSize(bytes: number, lang: Language): string {
  let unit = 0;
  let value = bytes;
  while (value >= STEP && unit < UNITS.length - 1) {
    value /= STEP;
    unit += 1;
  }
  const number = new Intl.NumberFormat(LOCALES[lang], { maximumFractionDigits: unit === 0 ? 0 : 1 }).format(value);
  return `${number} ${UNITS[unit]}`;
}

function pathOf(raw: string): string {
  try {
    return new URL(raw).pathname;
  } catch {
    return "";
  }
}

/** True when a direct file entry is audio rather than video. */
export function isAudioMedia(item: PopupMediaItem): boolean {
  if (item.kind !== "file") return false;
  return item.audio === true || AUDIO_EXT.test(item.title) || AUDIO_EXT.test(pathOf(item.url));
}

function qualityOrKind(item: PopupMediaItem, lang: Language): string {
  if (typeof item.height === "number" && item.height > 0) return `${item.height}p`;
  if (item.kind === "hls") return "HLS";
  if (item.kind === "dash") return "DASH";
  if (isAudioMedia(item)) return item.size === undefined ? (lang === "vi" ? "Âm thanh" : "Audio") : "";
  return "Video";
}

/** Formats the subtitle line: quality or kind, and size where known (e.g. `1080p · 738 MB`, `212 MB`). */
export function mediaMeta(item: PopupMediaItem, lang: Language): string {
  const parts: string[] = [];
  const label = qualityOrKind(item, lang);
  if (label !== "") parts.push(label);
  if (typeof item.size === "number" && item.size >= 0) parts.push(formatMediaSize(item.size, lang));
  return parts.join(" · ");
}

/** Determines whether a media row offers a Download button or explains why it cannot be downloaded. */
export function mediaRowState(item: PopupMediaItem, hasStreams: boolean | null, lang: Language): MediaRowState {
  if (item.protected) {
    return {
      kind: "note",
      text: lang === "vi" ? "Video có bảo vệ, không tải được" : "Protected video, cannot be downloaded",
    };
  }
  if ((item.kind === "hls" || item.kind === "dash") && hasStreams === false) {
    return {
      kind: "note",
      text: lang === "vi" ? "Chưa hỗ trợ loại video này" : "This video type is not supported yet",
    };
  }
  return { kind: "download" };
}

function addressKey(url: string): string {
  return url.replace(/#.*$/s, "");
}

function combineEntry(first: PopupMediaItem, incoming: PopupMediaItem): PopupMediaItem {
  const size = Math.max(first.size ?? 0, incoming.size ?? 0);
  const height = first.height ?? incoming.height;
  const audio = first.audio === true || incoming.audio === true;
  return {
    ...first,
    ...(size > 0 ? { size } : {}),
    ...(height !== undefined ? { height } : {}),
    ...(audio ? { audio: true } : {}),
    protected: first.protected || incoming.protected,
  };
}

/** Merges background webRequest media and page DOM media into one grouped list without losing metadata. */
export function mergeTabMedia(
  fromBackground: readonly PopupMediaItem[],
  fromPage: readonly PopupMediaItem[],
): PopupMediaItem[] {
  const byAddress = new Map<string, PopupMediaItem>();
  for (const entry of [...fromBackground, ...fromPage]) {
    const key = addressKey(entry.url);
    const existing = byAddress.get(key);
    byAddress.set(key, existing === undefined ? entry : combineEntry(existing, entry));
  }
  return group([...byAddress.values()]) as PopupMediaItem[];
}

/** The Web UI V26 video quality picker URL for a stream resolution. */
export function videoQualityUrl(id: string, origin: string | undefined): string {
  return `${origin ?? ENGINE_ORIGIN}/downloads/add/quality?id=${encodeURIComponent(id)}`;
}

/** Parses `GET /capabilities` and returns whether `media.streams` is present, or null when malformed. */
export function hasMediaStreamsCapability(value: unknown): boolean | null {
  if (value === null || typeof value !== "object") return null;
  const capabilities = (value as { capabilities?: unknown }).capabilities;
  if (!Array.isArray(capabilities)) return null;
  return capabilities.includes("media.streams");
}
