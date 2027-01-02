import type { Language } from "./shared.tsx";

export type PopupDownload = { id: string; name: string; state: string; done: number; size: number | null; desired: "running" | "paused" };
export type Mode = "running" | "paused" | "idle";

export const DOWNLOADS_QUERY = "/downloads?filter=state:running|paused&sort=-added&limit=5";
export const MAX_ROWS = 5;

function isRow(value: unknown): value is { id: string; name: string; state: string; done: number; size: number | null; desired_state: "running" | "paused" } {
  const row = value as { id?: unknown; name?: unknown; state?: unknown; done?: unknown; size?: unknown; desired_state?: unknown } | null;
  return (
    typeof row?.id === "string" &&
    typeof row.name === "string" &&
    typeof row.state === "string" &&
    typeof row.done === "number" &&
    (typeof row.size === "number" || row.size === null) &&
    (row.desired_state === "running" || row.desired_state === "paused")
  );
}

/** The rows of a GET /downloads answer; a row the popup cannot read is left out. */
export function asDownloads(value: unknown): PopupDownload[] {
  const items = (value as { items?: unknown } | null)?.items;
  const rows = Array.isArray(items) ? items.filter(isRow) : [];
  return rows.slice(0, MAX_ROWS).map((row) => ({ id: row.id, name: row.name, state: row.state, done: row.done, size: row.size, desired: row.desired_state }));
}

/** The total speed of a GET /summary answer; null when the answer has none. */
export function asSpeed(value: unknown): number | null {
  const speed = (value as { bytes_per_sec?: unknown } | null)?.bytes_per_sec;
  return typeof speed === "number" && speed >= 0 ? speed : null;
}

/** Running while any file is asked to run, paused when every file is paused, idle with none. */
export function modeOf(items: readonly PopupDownload[]): Mode {
  if (items.length === 0) return "idle";
  return items.some((item) => item.desired === "running") ? "running" : "paused";
}

/** Whole percent, never above 100; null when the size is not known. */
export function percentOf(item: PopupDownload): number | null {
  return item.size === null || item.size <= 0 ? null : Math.min(100, Math.floor((item.done / item.size) * 100));
}

/** The speed in MB/s with one decimal, as the app writes it. */
export function speedText(bytesPerSec: number, lang: Language): string {
  const number = new Intl.NumberFormat(lang === "vi" ? "vi-VN" : "en-US", { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  return `${number.format(bytesPerSec / 1_000_000)} MB/s`;
}
