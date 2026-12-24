export type Media = {
  kind: "file" | "hls" | "dash";
  url: string;
  title: string;
  height?: number;
  size?: number;
  protected: boolean;
};

type Answer = { url: string; type: string; size?: number };

const MIN_SIZE = 100 * 1024;
const HLS_TYPES = new Set(["application/vnd.apple.mpegurl", "application/x-mpegurl", "audio/mpegurl", "audio/x-mpegurl"]);
const DASH_TYPES = new Set(["application/dash+xml"]);
const PART_TYPES = new Set(["video/mp2t"]);
const PART_PATH = /\.(ts|m4s|cmfv|cmfa)$/;

function parse(url: string): URL | null {
  try {
    const parsed = new URL(url);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed : null;
  } catch {
    return null;
  }
}

function decode(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

function titleOf(url: URL): string {
  const last = url.pathname.split("/").filter(Boolean).pop();
  return last === undefined ? url.hostname : decode(last);
}

function kindOf(path: string, mime: string): Media["kind"] | null {
  if (HLS_TYPES.has(mime) || path.endsWith(".m3u8")) return "hls";
  if (DASH_TYPES.has(mime) || path.endsWith(".mpd")) return "dash";
  if (PART_TYPES.has(mime) || PART_PATH.test(path)) return null;
  return mime.startsWith("video/") || mime.startsWith("audio/") ? "file" : null;
}

/** Decides whether an answer of a server is a media entry the popup can offer. */
export function classify(r: Answer): Media | null {
  const url = parse(r.url);
  if (url === null) return null;
  const mime = r.type.replace(/;.*$/s, "").trim().toLowerCase();
  const kind = kindOf(url.pathname.toLowerCase(), mime);
  if (kind === null) return null;
  if (kind === "file" && r.size !== undefined && r.size < MIN_SIZE) return null;
  const media: Media = { kind, url: r.url, title: titleOf(url), protected: false };
  return r.size === undefined ? media : { ...media, size: r.size };
}

function addressOf(m: Media): string {
  return m.url.replace(/#.*$/s, "");
}

function folderOf(url: string): string {
  const path = url.replace(/[?#].*$/s, "");
  return path.slice(0, path.lastIndexOf("/") + 1);
}

function merge(found: Media[]): Media[] {
  const byAddress = new Map<string, Media>();
  for (const m of found) {
    const key = addressOf(m);
    const first = byAddress.get(key);
    const size = Math.max(first?.size ?? 0, m.size ?? 0);
    const base = first ?? m;
    byAddress.set(key, size > 0 ? { ...base, size } : base);
  }
  return [...byAddress.values()];
}

function isPartOf(m: Media, playlist: Media): boolean {
  const folder = folderOf(playlist.url);
  if (m === playlist || !m.url.startsWith(folder)) return false;
  return m.kind === "file" || folderOf(m.url).length > folder.length;
}

/** Parts of the same stream become one entry: same address once, files and variants under a playlist dropped. */
export function group(found: Media[]): Media[] {
  const merged = merge(found);
  const playlists = merged.filter((m) => m.kind !== "file");
  return merged.filter((m) => !playlists.some((p) => isPartOf(m, p)));
}
