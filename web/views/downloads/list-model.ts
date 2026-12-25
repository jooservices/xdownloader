import type { ListMode } from "@xdownloader/blocks/types.ts";
import type { Ran } from "@xdownloader/data";
import type { Key } from "@xdownloader/design/i18n";

export const LIST = "/downloads";
export const DEFAULT_SORT = "-added";
export const NARROW = "(max-width: 760px)";
export const ROW = 72;
export const ROW_NARROW = 100;
export const HEAD = 38;
export const HEAD_NARROW = 44;
export const OVERSCAN = 8;

export type Column = { id: string; label: Key; sort: string | null; extra: boolean; end: boolean; full: boolean };

// The engine sorts by name and state; the other columns are live values or not sent yet and cannot be sorted.
// Simple mode has no size column: the progress cell carries the sizes. The last four columns are for full mode.
export const COLUMNS: Column[] = [
  { id: "name", label: "list.name", sort: "name", extra: false, end: false, full: false },
  { id: "progress", label: "list.progress", sort: "state", extra: false, end: false, full: false },
  { id: "speed", label: "list.speed", sort: null, extra: true, end: true, full: false },
  { id: "left", label: "list.left", sort: null, extra: true, end: true, full: false },
  { id: "connections", label: "list.connections", sort: null, extra: true, end: true, full: true },
  { id: "parts", label: "list.parts", sort: null, extra: true, end: true, full: true },
  { id: "lane", label: "list.lane", sort: null, extra: true, end: false, full: true },
  { id: "errors", label: "list.errors", sort: null, extra: true, end: false, full: true },
];

/** The columns of a mode: full shows all of them, simple leaves out the ones for full. */
export function columnsFor(mode: ListMode): Column[] {
  return COLUMNS.filter((column) => mode === "full" || !column.full);
}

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

export type Press = "up" | "down" | "space" | "all" | "escape";
/** What a key asks of the list: move or choose, pause or start, remove, or open the menu of the row. */
export type Command = { kind: "press"; key: Press } | { kind: "toggle" } | { kind: "remove" } | { kind: "menu" };
type Typed = { key: string; shiftKey: boolean; ctrlKey: boolean; metaKey: boolean; altKey: boolean };

const PRESSES = new Map<string, Press>([["ArrowUp", "up"], ["ArrowDown", "down"], [" ", "space"], ["Escape", "escape"]]);

function plain(e: Typed): Command | undefined {
  const key = PRESSES.get(e.key);
  if (key !== undefined) {
    return { kind: "press", key };
  }
  if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
    return { kind: "menu" };
  }
  if (e.key === "Delete") {
    return { kind: "remove" };
  }
  return e.key.toLowerCase() === "p" ? { kind: "toggle" } : undefined;
}

export function commandOf(e: Typed): Command | undefined {
  if (e.altKey) {
    return undefined;
  }
  if (e.ctrlKey || e.metaKey) {
    return e.key.toLowerCase() === "a" ? { kind: "press", key: "all" } : undefined;
  }
  return plain(e);
}

/** A number with the groups of the language: 10.000 in Vietnamese, 10,000 in English. */
export function grouped(n: number, lang: "vi" | "en"): string {
  return new Intl.NumberFormat(lang === "vi" ? "vi-VN" : "en-US").format(n);
}

/** The box in the head: all chosen, none, or some. */
export function tickOf(all: boolean, chosen: number, loaded: number): boolean | "some" {
  if (all || (chosen > 0 && chosen === loaded)) {
    return true;
  }
  return chosen === 0 ? false : "some";
}

const MISSING = "download.missing";

/** The code to tell the user. A row that another client already removed is no problem: the others went on. */
export function problemOf(done: Ran): string | undefined {
  if (done.kind === "failed") {
    return done.code;
  }
  return done.results.find((item) => !item.ok && item.code !== MISSING)?.code ?? undefined;
}
