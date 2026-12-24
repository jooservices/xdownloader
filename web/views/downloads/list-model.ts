import type { Key } from "@xdownloader/design/i18n";

export const LIST = "/downloads";
export const DEFAULT_SORT = "-added";
export const NARROW = "(max-width: 760px)";
export const ROW = 72;
export const ROW_NARROW = 100;
export const HEAD = 38;
export const HEAD_NARROW = 44;
export const OVERSCAN = 8;

export type Column = { id: string; label: Key; sort: string | null; extra: boolean };

// The engine sorts by name, size and state; the speed and the time left are only live values and cannot be sorted.
export const COLUMNS: Column[] = [
  { id: "name", label: "list.name", sort: "name", extra: false },
  { id: "progress", label: "list.progress", sort: "state", extra: false },
  { id: "size", label: "list.size", sort: "size", extra: true },
  { id: "speed", label: "list.speed", sort: null, extra: true },
  { id: "left", label: "list.left", sort: null, extra: true },
];

/** The first click sorts up, the second down, the third goes back to the newest first. */
export function nextSort(current: string, key: string): string {
  if (current === key) {
    return `-${key}`;
  }
  return current === `-${key}` ? DEFAULT_SORT : key;
}

export function ariaSort(current: string, key: string | null): "ascending" | "descending" | "none" {
  if (key === null || (current !== key && current !== `-${key}`)) {
    return "none";
  }
  return current === key ? "ascending" : "descending";
}

/** The ids between two places, both ends included, for the rows that are loaded. */
export function between(from: number, to: number, idAt: (index: number) => string | undefined): string[] {
  const ids: string[] = [];
  for (let at = Math.min(from, to); at <= Math.max(from, to); at += 1) {
    const id = idAt(at);
    if (id !== undefined) {
      ids.push(id);
    }
  }
  return ids;
}

/** A click on a box: with shift it adds the range from the last click, else it flips one id. */
export function picked(old: ReadonlySet<string>, ids: string[], id: string): Set<string> {
  const next = new Set(old);
  if (ids.length > 1) {
    ids.forEach((one) => next.add(one));
  } else if (!next.delete(id)) {
    next.add(id);
  }
  return next;
}
