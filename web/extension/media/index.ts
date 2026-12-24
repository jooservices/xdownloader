import { classify, group, type Media } from "./detect.ts";

export type { Media };

export type Seen = { url: string; type: string; size?: number };

export type Detector = {
  see(answer: Seen): void;
  markProtected(): void;
  list(): Media[];
};

type Header = { name: string; value?: string };
type Details = { url: string; responseHeaders?: Header[] };

/** One detector per page: collects what is seen and lists it grouped, marked protected when DRM was asked for. */
export function createDetector(): Detector {
  const found: Media[] = [];
  let drm = false;
  return {
    see(answer) {
      const media = classify(answer);
      if (media !== null) found.push(media);
    },
    markProtected() {
      drm = true;
    },
    list() {
      return group(found).map((m) => ({ ...m, protected: drm }));
    },
  };
}

function headerOf(details: Details, name: string): string | undefined {
  return details.responseHeaders?.find((h) => h.name.toLowerCase() === name)?.value;
}

function wholeSize(details: Details): number | undefined {
  const range = /\/(\d+)$/.exec(headerOf(details, "content-range") ?? "");
  const text = range?.[1] ?? headerOf(details, "content-length");
  const size = Number(text);
  return text !== undefined && Number.isFinite(size) ? size : undefined;
}

/** Turns the details of a webRequest answer into what the detector needs. */
export function toSeen(details: Details): Seen {
  const seen: Seen = { url: details.url, type: headerOf(details, "content-type") ?? "" };
  const size = wholeSize(details);
  return size === undefined ? seen : { ...seen, size };
}

type WebRequest = {
  onHeadersReceived: {
    addListener(callback: (details: Details) => void, filter: { urls: string[] }, extra: string[]): void;
  };
};

/** Watches the types of answers; it only reads (no "blocking"). */
export function watchResponses(webRequest: WebRequest, onSeen: (seen: Seen) => void): void {
  webRequest.onHeadersReceived.addListener((details) => onSeen(toSeen(details)), { urls: ["<all_urls>"] }, ["responseHeaders"]);
}

type MediaElement = { localName: string; src?: string; currentSrc?: string; type?: string };

/** Reads video, audio and source elements of a page. */
export function scanElements(root: { querySelectorAll(selector: string): Iterable<MediaElement> }, onSeen: (seen: Seen) => void): void {
  for (const el of root.querySelectorAll("video, audio, source")) {
    const url = el.currentSrc || el.src;
    if (!url) continue;
    onSeen({ url, type: el.type || (el.localName === "audio" ? "audio/*" : "video/*") });
  }
}

type KeyNavigator = { requestMediaKeySystemAccess: (...args: unknown[]) => unknown };

/** Tells when the page asks for a key system, which means its media is protected. The call goes on unchanged. */
export function hookDrm(nav: KeyNavigator, onDrm: () => void): void {
  const original = nav.requestMediaKeySystemAccess;
  nav.requestMediaKeySystemAccess = (...args) => {
    onDrm();
    return original.apply(nav, args);
  };
}
