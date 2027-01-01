import { PAGE_QUERY } from "../capture/menus.ts";
import { classify, group, type Media } from "./detect.ts";
import { createDetector, toSeen, type Detector, type Seen } from "./index.ts";

/** Runtime message from the popup asking the background for media detected in one tab. */
export const TAB_MEDIA_QUERY = "tab-media";
/** Runtime message from a content script reporting DOM media elements found in its tab. */
export const MEDIA_SEEN_EVENT = "tab-media-seen";
/** Runtime message from a content script reporting a DRM key-system request in its tab. */
export const MEDIA_DRM_EVENT = "tab-media-drm";

export type DetectedMedia = Media & { audio?: boolean };

export interface TabMediaTracker {
  see(tabId: number, answer: Seen): void;
  markProtected(tabId: number): void;
  list(tabId: number): Media[];
  clear(tabId: number): void;
  answerMessage(message: unknown, senderTabId: number | undefined, respond: (answer: unknown) => void): boolean;
}

function asSeen(value: unknown): Seen | null {
  if (value === null || typeof value !== "object") return null;
  const row = value as { url?: unknown; type?: unknown; size?: unknown };
  if (typeof row.url !== "string" || typeof row.type !== "string") return null;
  return typeof row.size === "number" && Number.isFinite(row.size)
    ? { url: row.url, type: row.type, size: row.size }
    : { url: row.url, type: row.type };
}

/** Keeps one XDWL-287 media detector per browser tab and serves popup/content-script messages. */
export function createTabMedia(): TabMediaTracker {
  const detectors = new Map<number, Detector>();

  function detectorFor(tabId: number): Detector | null {
    if (tabId < 0) return null;
    let detector = detectors.get(tabId);
    if (detector === undefined) {
      detector = createDetector();
      detectors.set(tabId, detector);
    }
    return detector;
  }

  function see(tabId: number, answer: Seen): void {
    detectorFor(tabId)?.see(answer);
  }

  function markProtected(tabId: number): void {
    detectorFor(tabId)?.markProtected();
  }

  function list(tabId: number): Media[] {
    return detectors.get(tabId)?.list() ?? [];
  }

  function clear(tabId: number): void {
    detectors.delete(tabId);
  }

  function recordSeen(items: unknown, senderTabId: number | undefined): void {
    if (!Array.isArray(items) || senderTabId === undefined) return;
    for (const entry of items) {
      const seen = asSeen(entry);
      if (seen !== null) see(senderTabId, seen);
    }
  }

  function answerMessage(message: unknown, senderTabId: number | undefined, respond: (answer: unknown) => void): boolean {
    const row = message as { type?: unknown; tabId?: unknown; items?: unknown } | null;
    if (row?.type === TAB_MEDIA_QUERY && typeof row.tabId === "number") {
      respond({ media: list(row.tabId) });
      return true;
    }
    if (row?.type === MEDIA_SEEN_EVENT) {
      recordSeen(row.items, senderTabId);
      respond({});
      return true;
    }
    if (row?.type === MEDIA_DRM_EVENT) {
      if (senderTabId !== undefined) markProtected(senderTabId);
      respond({});
      return true;
    }
    return false;
  }

  return { see, markProtected, list, clear, answerMessage };
}

type TabResponseDetails = {
  tabId?: number;
  url: string;
  responseHeaders?: { name: string; value?: string }[];
};

type TabWebRequest = {
  onHeadersReceived: {
    addListener(callback: (details: TabResponseDetails) => void, filter: { urls: string[] }, extra: string[]): void;
  };
};

/** Watches response headers per tab without blocking and feeds detected media to the tracker. */
export function watchTabResponses(webRequest: TabWebRequest, tracker: Pick<TabMediaTracker, "see">): void {
  webRequest.onHeadersReceived.addListener(
    (details) => {
      if (typeof details.tabId === "number" && details.tabId >= 0) {
        tracker.see(details.tabId, toSeen(details));
      }
    },
    { urls: ["<all_urls>"] },
    ["responseHeaders"],
  );
}

export type DomMediaElement = {
  localName: string;
  src?: string;
  currentSrc?: string;
  type?: string;
  videoHeight?: number;
};

function isAudioElement(el: DomMediaElement, type: string): boolean {
  return el.localName === "audio" || type.toLowerCase().startsWith("audio/");
}

function heightOf(el: DomMediaElement): number | undefined {
  return typeof el.videoHeight === "number" && el.videoHeight > 0 ? el.videoHeight : undefined;
}

function elementMedia(el: DomMediaElement): DetectedMedia | null {
  const url = el.currentSrc || el.src;
  if (!url) return null;
  const type = el.type || (el.localName === "audio" ? "audio/*" : "video/*");
  const base = classify({ url, type });
  if (base === null) return null;
  const height = heightOf(el);
  const audio = base.kind === "file" && isAudioElement(el, type);
  return {
    ...base,
    ...(height !== undefined ? { height } : {}),
    ...(audio ? { audio: true } : {}),
  };
}

/** Reads DOM video, audio and source elements of a page, keeping video height and audio flags. */
export function scanPageMedia(root: { querySelectorAll(selector: string): Iterable<DomMediaElement> }): DetectedMedia[] {
  const found: DetectedMedia[] = [];
  for (const el of root.querySelectorAll("video, audio, source")) {
    const item = elementMedia(el);
    if (item !== null) found.push(item);
  }
  return group(found) as DetectedMedia[];
}

/** Answers `{ type: PAGE_QUERY, what: "media" }` inside a content script; undefined for other messages. */
export function answerTabMediaQuery(message: unknown, doc: Document): { media: DetectedMedia[] } | undefined {
  const row = message as { type?: unknown; what?: unknown } | null;
  if (row?.type !== PAGE_QUERY || row.what !== "media") return undefined;
  return { media: scanPageMedia(doc) };
}
