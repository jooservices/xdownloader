import { bytes, type Language } from "@xdownloader/design/i18n";
import type { Download, FileEntry } from "@xdownloader/data";

export type MediaType = "video" | "audio" | "image" | "unsupported";
export type ArchiveRow = {
  kind: "folder" | "file";
  path: string;
  name: string;
  depth: number;
  size: number;
  paths: string[];
  selected: boolean;
  indeterminate: boolean;
};

const VIDEO = new Set(["mp4", "m4v", "mov", "webm", "ogv"]);
const AUDIO = new Set(["mp3", "m4a", "aac", "wav", "ogg", "opus", "flac"]);
const IMAGE = new Set(["png", "jpg", "jpeg", "gif", "webp", "bmp", "avif", "svg"]);

export function mediaType(name: string, kind?: Download["kind"]): MediaType {
  if (kind === "video") return "video";
  if (kind === "audio") return "audio";
  const extension = name.split(".").at(-1)!.toLowerCase();
  if (VIDEO.has(extension)) return "video";
  if (AUDIO.has(extension)) return "audio";
  return IMAGE.has(extension) ? "image" : "unsupported";
}

export function archiveFiles(entries: FileEntry[]): FileEntry[] {
  return entries.filter((entry) => !entries.some((candidate) => candidate.path.startsWith(`${entry.path}/`)));
}

function picked(paths: string[], selected: ReadonlySet<string>): { selected: boolean; indeterminate: boolean } {
  const count = paths.filter((path) => selected.has(path)).length;
  return { selected: count === paths.length, indeterminate: count > 0 && count < paths.length };
}

export function archiveRows(entries: FileEntry[], selected: ReadonlySet<string>): ArchiveRow[] {
  const leaves = archiveFiles(entries);
  const directories = new Map<string, { depth: number; paths: string[] }>();
  for (const file of leaves) {
    const parts = file.path.split("/").filter(Boolean);
    for (let depth = 0; depth < parts.length - 1; depth += 1) {
      const path = parts.slice(0, depth + 1).join("/");
      const directory = directories.get(path) ?? { depth, paths: [] };
      directory.paths.push(file.path);
      directories.set(path, directory);
    }
  }
  const rows: ArchiveRow[] = [];
  const emitted = new Set<string>();
  for (const file of leaves) {
    const parts = file.path.split("/").filter(Boolean);
    for (let depth = 0; depth < parts.length - 1; depth += 1) {
      const path = parts.slice(0, depth + 1).join("/");
      if (!emitted.has(path)) {
        emitted.add(path);
        const group = directories.get(path)!;
        const state = picked(group.paths, selected);
        const explicit = entries.find((entry) => entry.path === path);
        rows.push({ kind: "folder", path, name: parts[depth]!, depth, size: explicit?.size ?? leaves.filter((entry) => group.paths.includes(entry.path)).reduce((sum, entry) => sum + entry.size, 0), paths: group.paths, ...state });
      }
    }
    rows.push({ kind: "file", path: file.path, name: parts.at(-1)!, depth: Math.max(0, parts.length - 1), size: file.size, paths: [file.path], selected: selected.has(file.path), indeterminate: false });
  }
  return rows;
}

export function previewFile(download: Download | undefined, entries: FileEntry[]): { name: string; path?: string; type: MediaType } {
  const leaves = archiveFiles(entries);
  if (download?.kind === "archive") {
    const media = leaves.map((entry) => ({ entry, type: mediaType(entry.path) }));
    const chosen = media.find((item) => item.type === "video" || item.type === "audio") ?? media.find((item) => item.type === "image");
    if (chosen === undefined) return { name: "", type: "unsupported" };
    return { name: chosen.entry.path.split("/").at(-1)!, path: chosen.entry.path, type: chosen.type };
  }
  const name = download?.name ?? "";
  return { name, type: mediaType(name, download?.kind) };
}

export function selectedCount(entries: FileEntry[], selected: ReadonlySet<string>): number {
  return archiveFiles(entries).filter((entry) => selected.has(entry.path)).length;
}

export function fileSize(size: number, language: Language): string {
  if (size < 1_000_000_000) return bytes(size, language);
  const locale = language === "vi" ? "vi-VN" : "en-US";
  const gigabytes = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(size / 1_000_000_000);
  return `${gigabytes} GB`;
}

export function selectedSize(entries: FileEntry[], selected: ReadonlySet<string>, language: Language): string {
  const total = archiveFiles(entries).filter((entry) => selected.has(entry.path)).reduce((sum, entry) => sum + entry.size, 0);
  if (total >= 1_000_000_000) return fileSize(total, language);
  const megabytes = total / 1_000_000;
  if (Number.isInteger(megabytes)) {
    const locale = language === "vi" ? "vi-VN" : "en-US";
    return `${new Intl.NumberFormat(locale, { maximumFractionDigits: 0 }).format(megabytes)} MB`;
  }
  return bytes(total, language);
}
