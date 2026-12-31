import { durationText, sizeText } from "@xdownloader/blocks/format.ts";
import type { ListMode } from "@xdownloader/blocks/types.ts";
import { parseToolbar, type Download, type DownloadChange, type Preferences, type Ran, type Saved } from "@xdownloader/data";
import { speed, type Key, type Language, type SpeedUnit, type Values } from "@xdownloader/design/i18n";
import { removeAddress } from "../add/confirm-model.ts";
import { columnsFor, LIST } from "./list-model.ts";
import type { SelectionTarget } from "./useSelection.ts";

export type ColumnId = Preferences["columns"][number];
export type ToolId = Preferences["toolbar"][number];

/** The columns a person can show, in the order the engine lists them. Widths are the track minimums. */
export const columns: Record<ColumnId, { title: Key; width: number }> = {
  name: { title: "list.name", width: 240 },
  progress: { title: "list.progress", width: 190 },
  size: { title: "list.size", width: 110 },
  speed: { title: "list.speed", width: 96 },
  left: { title: "list.left", width: 120 },
  added: { title: "list.added", width: 140 },
  site: { title: "list.site", width: 160 },
};

export const tools: Record<ToolId, { title: Key }> = {
  add: { title: "columns.tool.add" },
  pause_all: { title: "columns.tool.pause_all" },
  resume_all: { title: "columns.tool.resume_all" },
  stop_after: { title: "columns.tool.stop_after" },
  schedule: { title: "columns.tool.schedule" },
  remove: { title: "columns.tool.remove" },
};

export const COLUMN_IDS = Object.keys(columns) as ColumnId[];
export const TOOL_IDS = Object.keys(tools) as ToolId[];

const SORTABLE: Partial<Record<ColumnId, string>> = { name: "name", progress: "state" };
const END = new Set<ColumnId>(["size", "speed", "left"]);
const DASH = "\u2014";

export type Field = { id: string; title: Key; sort: string | null; extra: boolean; end: boolean };
export type CellItem = { name: string; site: string; size: number | null; done: number; added_at: string };
export type CellLive = { done: number; size: number | null; bytes_per_sec: number; left_seconds: number | null };
type Say = (key: Key, values?: Values) => string;

export function sortOf(id: ColumnId): string | null {
  return SORTABLE[id] ?? null;
}

export function endOf(id: ColumnId): boolean {
  return END.has(id);
}

/** Names the engine stored that this view does not know, and repeats, are left out. */
export function knownIds<T extends string>(order: readonly T[], raw: readonly string[] | undefined): T[] {
  const allowed = new Set<string>(order);
  const seen = new Set<string>();
  const kept: T[] = [];
  for (const id of raw ?? []) {
    if (allowed.has(id) && !seen.has(id)) {
      seen.add(id);
      kept.push(id as T);
    }
  }
  return kept;
}

export function reorder<T>(list: readonly T[], index: number, step: -1 | 1): T[] {
  const next = index + step;
  if (index < 0 || next < 0 || index >= list.length || next >= list.length) {
    return [...list];
  }
  const copy = [...list];
  const moved = copy[index] as T;
  copy[index] = copy[next] as T;
  copy[next] = moved;
  return copy;
}

export function place<T>(order: readonly T[], chosen: readonly T[]): T[] {
  const on = new Set<T>(chosen);
  return [...chosen, ...order.filter((id) => !on.has(id))];
}

export function sameList(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((id, index) => id === b[index]);
}

export function chosenFields(raw: readonly string[]): Field[] {
  return knownIds(COLUMN_IDS, raw).map((id) => ({
    id,
    title: columns[id].title,
    sort: sortOf(id),
    extra: false,
    end: endOf(id),
  }));
}

export function modeFields(mode: ListMode): Field[] {
  return columnsFor(mode).map((column) => ({
    id: column.id,
    title: column.label,
    sort: column.sort,
    extra: column.extra,
    end: column.end,
  }));
}

/** One track per chosen column. An empty choice still leaves a track so the grid stays valid. */
export function tracks(ids: readonly ColumnId[]): string {
  if (ids.length === 0) {
    return "minmax(0, 1fr)";
  }
  return ids.map((id) => `minmax(${columns[id].width}px, 1fr)`).join(" ");
}

export type Layout = { custom: boolean; picker: boolean; fields: Field[]; ids: readonly ColumnId[] | undefined; tracks: string; unit: SpeedUnit };

/** A non-empty known choice replaces the mode columns. An empty choice keeps them and still opens the picker. */
export function layoutOf(mode: ListMode, preferences: Preferences | undefined): Layout {
  const unit = preferences?.speed_unit ?? "MB/s";
  if (preferences === undefined) {
    return { custom: false, picker: false, fields: modeFields(mode), ids: undefined, tracks: "", unit };
  }
  const ids = knownIds(COLUMN_IDS, preferences.columns);
  if (ids.length === 0) {
    return { custom: false, picker: true, fields: modeFields(mode), ids: undefined, tracks: "", unit };
  }
  return { custom: true, picker: true, fields: chosenFields(ids), ids, tracks: tracks(ids), unit };
}

export function toolIds(preferences: Preferences | undefined): ToolId[] | undefined {
  if (preferences === undefined) {
    return undefined;
  }
  return parseToolbar(preferences.toolbar);
}

export function problemCode(saved: Saved): string | undefined {
  if (saved.kind === "failed") {
    return saved.code;
  }
  return saved.kind === "conflict" ? "revision.old" : undefined;
}

function measured(item: CellItem, live: CellLive | undefined): { done: number; size: number | null } {
  if (live === undefined) {
    return { done: item.done, size: item.size };
  }
  return { done: live.done, size: live.size };
}

function sizeCell(size: number | null, lang: Language): string {
  return size === null ? DASH : sizeText(size, lang);
}

function percent(done: number, size: number | null): string {
  if (size === null || size <= 0) {
    return DASH;
  }
  return `${Math.floor((done / size) * 100)}%`;
}

function leftText(live: CellLive | undefined, say: Say): string {
  if (live?.left_seconds == null) {
    return "";
  }
  return durationText(live.left_seconds, say);
}

function addedText(iso: string, lang: Language): string {
  const time = Date.parse(iso);
  if (Number.isNaN(time)) {
    return DASH;
  }
  const locale = lang === "vi" ? "vi-VN" : "en-US";
  return new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(time);
}

const TEXT: Record<ColumnId, (item: CellItem, live: CellLive | undefined, lang: Language, unit: SpeedUnit, say: Say) => string> = {
  name: (item) => item.name,
  site: (item) => item.site,
  size: (item, live, lang) => sizeCell(measured(item, live).size, lang),
  progress: (item, live) => percent(measured(item, live).done, measured(item, live).size),
  speed: (_item, live, lang, unit) => (live === undefined ? "" : speed(live.bytes_per_sec, unit, lang)),
  left: (_item, live, _lang, _unit, say) => leftText(live, say),
  added: (item, _live, lang) => addedText(item.added_at, lang),
};

export function cellText(id: ColumnId, item: CellItem, live: CellLive | undefined, lang: Language, unit: SpeedUnit, say: Say): string {
  return TEXT[id](item, live, lang, unit, say);
}

export function firstRunning<T extends { state: string }>(ids: readonly string[], read: (id: string) => T | undefined): T | undefined {
  for (const id of ids) {
    const item = read(id);
    if (item !== undefined && item.state === "running") {
      return item;
    }
  }
  return undefined;
}

export function itemAt<T>(list: { indexOf(id: string): number | undefined; at(index: number): T | undefined }, id: string): T | undefined {
  const index = list.indexOf(id);
  return index === undefined ? undefined : list.at(index);
}

/** Flip stop-after on the first running download. The change goes through the store, which sends If-Match. */
export async function markStopAfter(
  item: Download | undefined,
  change: (id: string, body: DownloadChange) => Promise<Saved>,
): Promise<string | undefined> {
  if (item === undefined) {
    return undefined;
  }
  const extras = { ...item.extras, stop_queue_after: !item.extras.stop_queue_after };
  return problemCode(await change(item.id, { extras }));
}

export type PressAct = {
  go(path: string): void;
  running: Download | undefined;
  selection?: SelectionTarget | undefined;
  change(id: string, body: DownloadChange): Promise<Saved>;
  pauseAll(): Promise<Saved>;
  resumeAll(): Promise<Ran>;
  say(code: string | undefined): void;
};

const ROUTE_TOOLS: Partial<Record<ToolId, string>> = {
  add: `${LIST}/add`,
  schedule: "/schedule",
};

export function toolDisabled(id: ToolId, off: boolean, running: Download | undefined, selection: SelectionTarget | undefined): boolean {
  if (off) {
    return true;
  }
  if (id === "stop_after") {
    return running === undefined;
  }
  return id === "remove" && selection === undefined;
}

export async function runPress(id: ToolId, act: PressAct): Promise<void> {
  const path = ROUTE_TOOLS[id];
  if (path !== undefined) {
    act.go(path);
    return;
  }
  if (id === "remove") {
    if (act.selection !== undefined) {
      act.go(removeAddress(act.selection.scope, act.selection.count));
    }
    return;
  }
  if (id === "pause_all") {
    act.say(problemCode(await act.pauseAll()));
    return;
  }
  if (id === "resume_all") {
    const done = await act.resumeAll();
    act.say(done.kind === "failed" ? done.code : undefined);
    return;
  }
  act.say(await markStopAfter(act.running, act.change));
}
