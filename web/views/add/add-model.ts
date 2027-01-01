import type { NewDownload, Probe, Queue, Resolution, Root } from "@xdownloader/data";
import { mediaItems } from "./video-quality-model.ts";

export type Kind = "video" | "audio" | "image" | "document" | "program" | "archive" | "other";
export type Step = "none" | "pick" | "quality" | "torrent" | "duplicate";

const LINK = /^(https?|s?ftp|magnet):/i;
const UNITS = ["B", "KB", "MB", "GB", "TB"];
const LOCALES = { vi: "vi-VN", en: "en-US" } as const;

// A cURL command is read by XDWL-298; until then only a plain link starts a check.
export const isLink = (text: string): boolean => LINK.test(text.trim());

export type More = {
  name: string;
  tags: string[];
  connections: number;
  lane: string;
  checksum: string;
  inOrder: boolean;
};

export const NO_MORE: More = { name: "", tags: [], connections: 0, lane: "", checksum: "", inOrder: false };

const ARCHIVE = /\.(zip|7z|rar|tar|gz|xz|bz2)$/i;
const PROGRAM = /\.(exe|msi|dmg|iso|deb|rpm|pkg|appimage)$/i;

export function kindOf(probe: Probe): Kind {
  const type = probe.content_type ?? "";
  const family = (["video", "audio", "image"] as const).find((name) => type.startsWith(`${name}/`));
  if (family !== undefined) {
    return family;
  }
  if (type.startsWith("text/") || type === "application/pdf") {
    return "document";
  }
  if (ARCHIVE.test(probe.name)) {
    return "archive";
  }
  return PROGRAM.test(probe.name) ? "program" : "other";
}

// What the dialog cannot finish alone: the next view the kind of the link needs.
export function stepOf(probe: Probe): Step {
  if (probe.duplicate_of !== null || probe.exists) {
    return "duplicate";
  }
  const steps = { file: "none", page: "pick", media: "quality", torrent: "torrent" } as const;
  return steps[probe.kind];
}

export function pickRoot(roots: Root[], chosen: string): string {
  const named = roots.find((root) => root.id === chosen);
  return (named ?? roots.find((root) => root.default) ?? roots[0])?.id ?? "";
}

export function pickQueue(queues: Queue[], chosen: string): string {
  return (queues.find((queue) => queue.id === chosen) ?? queues[0])?.id ?? "";
}

// 1 MB = 1,000,000 bytes, as everywhere in the app: 378 MB, 5,9 GB, 1,8 TB.
export function sizeText(bytes: number, language: keyof typeof LOCALES): string {
  let value = bytes;
  let unit = 0;
  while (value >= 1000 && unit < UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const digits = value >= 100 || unit === 0 ? 0 : 1;
  const number = new Intl.NumberFormat(LOCALES[language], { maximumFractionDigits: digits }).format(value);
  return `${number} ${UNITS[unit]}`;
}

type Want = { link: string; probe: Probe; root: string; queue: string; more: More; later: boolean };

function extrasOf(more: More): NewDownload["extras"] {
  if (more.lane === "" && more.checksum === "" && !more.inOrder) {
    return undefined;
  }
  return {
    lane: more.lane === "" ? null : more.lane,
    proxy: null,
    credential: null,
    headers: [],
    checksum: more.checksum === "" ? null : { algorithm: "sha256", value: more.checksum.trim() },
    in_order: more.inOrder,
    browser_like: false,
    start_at: null,
    stop_queue_after: false,
    node: null,
    when_done: "nothing",
  };
}

export function toDraft(want: Want): NewDownload {
  const { more, probe } = want;
  const name = more.name.trim();
  const draft: NewDownload = {
    url: want.link.trim(),
    draft: probe.draft,
    desired_state: want.later ? "paused" : "running",
    plan: {
      connections: more.connections > 0 ? more.connections : null,
      bytes_per_sec: null,
      queue: want.queue === "" ? null : want.queue,
      priority: 0,
    },
  };
  if (want.root !== "") {
    draft.target = { root: want.root, folder: "", name: name === "" || name === probe.name ? null : name };
  }
  const extras = extrasOf(more);
  return extras === undefined ? draft : { ...draft, extras };
}

// What a resolved video link needs: one quality is added as it is, any other count goes to the quality dialog (V26),
// which also shows the "no quality found" message for none. The one place that counts, for every view that adds a video.
export function qualityStep(resolution: Resolution): "add" | "ask" {
  return mediaItems(resolution.items).length === 1 ? "add" : "ask";
}
