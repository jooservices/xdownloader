import type { Queue, Saved } from "@xdownloader/data";
import type { Key, Values } from "@xdownloader/design/i18n";

/** 1 MB is 1,000,000 bytes, as everywhere else in the app. */
const MB = 1_000_000;

export type Field = "files_at_once" | "per_site" | "bytes_per_sec";
export type Spec = {
  field: Field;
  label: Key;
  hint?: Key;
  unit?: Key | "MB/s";
  show(value: number | null | undefined): number | string;
  send(typed: number | string): number | null;
};

const count = (typed: number | string): number => Math.max(1, Math.floor(Number(typed)));

/** What a queue lets the user set. A speed of 0 is no limit and is sent as null; an empty "per website" is no limit too. */
export const SPECS: readonly Spec[] = [
  { field: "files_at_once", label: "queues.files_at_once", show: (value) => value ?? "", send: count },
  { field: "bytes_per_sec", label: "queues.speed", hint: "queues.speed_hint", unit: "MB/s", show: (value) => (value ?? 0) / MB, send: (typed) => (Number(typed) > 0 ? Math.round(Number(typed) * MB) : null) },
  { field: "per_site", label: "queues.per_site", unit: "queues.file_unit", show: (value) => value ?? "", send: (typed) => (typed === "" ? null : count(typed)) },
];

/** The queue as the "new queue" form first shows it. */
export const BLANK = { name: "", files_at_once: 3, per_site: null, bytes_per_sec: null, paused: false } as const;

/** The same ids with the one at `from` put at `to`. */
export function moved(ids: readonly string[], from: number, to: number): string[] {
  const next = [...ids];
  next.splice(to, 0, ...next.splice(from, 1));
  return next;
}

const PRIORITY: Record<number, Key> = { 1: "properties.priority_high", 0: "properties.priority_normal", [-1]: "properties.priority_low" };
export const priorityKey = (priority: number): Key => PRIORITY[priority] as Key;

/** The words for a save that did not go through; nothing for one that did. */
export function noticeOf(saved: Saved, t: (key: Key, values?: Values) => string): string {
  if (saved.kind === "saved") {
    return "";
  }
  return saved.kind === "conflict" ? t("queues.conflict") : t("queues.failed", { code: saved.code });
}

/** The queue chosen, or the first one when it is gone. */
export const chosenOf = (queues: readonly Queue[], id: string): Queue => queues.find((one) => one.id === id) ?? (queues[0] as Queue);
