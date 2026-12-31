import type { DownloadList, Scope } from "@xdownloader/data";
import { useCallback, useState, useSyncExternalStore } from "react";
import { between, picked, type Press } from "./list-model.ts";

/** cursor: the row the keyboard is on; anchor: where a range began; all: everything that fits the filter, loaded or not. */
export type Selection = { cursor: string | null; anchor: string | null; ids: ReadonlySet<string>; all: boolean };

/** The active selection formatted for removal actions: explicit ids or a filter with its matching count. */
export type SelectionTarget = { scope: Scope; count: number };

let currentSelection: SelectionTarget | undefined;
const selectionWatchers = new Set<() => void>();

export function setListSelection(next: SelectionTarget | undefined): void {
  currentSelection = next;
  selectionWatchers.forEach((watch) => watch());
}

const watchSelection = (watch: () => void): (() => void) => {
  selectionWatchers.add(watch);
  return () => void selectionWatchers.delete(watch);
};

const readSelection = (): SelectionTarget | undefined => currentSelection;

/** The selection published by the download list, shared with the command palette across route navigation. */
export function useListSelection(): SelectionTarget | undefined {
  return useSyncExternalStore(watchSelection, readSelection);
}

/** Explicit selection for toolbar and palette removal actions (cursor alone without chosen rows returns undefined). */
export function selectedTarget(selection: Selection, filter: string, total: number): SelectionTarget | undefined {
  if (selection.all) {
    return { scope: { filter }, count: total };
  }
  if (selection.ids.size > 0) {
    const ids = [...selection.ids];
    return { scope: { ids }, count: ids.length };
  }
  return undefined;
}

export const NOTHING: Selection = { cursor: null, anchor: null, ids: new Set(), all: false };
const STEP = { up: -1, down: 1 };

// An id that is still in the list.
function known(id: string | null, order: string[]): string | undefined {
  return id !== null && order.includes(id) ? id : undefined;
}

function range(from: string, to: string, order: string[]): string[] {
  return between(order.indexOf(from), order.indexOf(to), (at) => order[at]);
}

function move(s: Selection, step: number, shift: boolean, order: string[]): Selection {
  const here = known(s.cursor, order);
  const at = here === undefined ? 0 : Math.min(order.length - 1, Math.max(0, order.indexOf(here) + step));
  const cursor = order[at] as string;
  if (!shift) {
    return { ...s, cursor, anchor: cursor };
  }
  const anchor = known(s.anchor, order) ?? here ?? cursor;
  return { ...s, cursor, anchor, ids: new Set([...s.ids, ...range(anchor, cursor, order)]) };
}

function space(s: Selection, shift: boolean, order: string[]): Selection {
  const id = known(s.cursor, order);
  if (id === undefined) {
    return s;
  }
  if (shift) {
    const anchor = known(s.anchor, order) ?? id;
    return { ...s, anchor, ids: new Set([...s.ids, ...range(anchor, id, order)]) };
  }
  return { ...s, anchor: id, all: false, ids: picked(s.all ? new Set(order) : s.ids, [], id) };
}

/** Arrows move, space chooses, shift adds a range, control and A chooses all, escape none. */
export function reduce(s: Selection, key: Press, shift: boolean, order: string[]): Selection {
  if (order.length === 0) {
    return s;
  }
  if (key === "all") {
    return { ...s, ids: new Set(order), all: true };
  }
  if (key === "escape") {
    return { ...s, anchor: null, ids: new Set(), all: false };
  }
  return key === "space" ? space(s, shift, order) : move(s, STEP[key], shift, order);
}

/** The choice of a list: the keyboard and the boxes of the rows change the same state. A search word cannot be said to the engine as a filter, so then "all" means the rows that are loaded. */
export function useSelection(list: DownloadList, byFilter: boolean) {
  const [selection, set] = useState<Selection>(NOTHING);
  const press = useCallback(
    (key: Press, shift: boolean) =>
      set((old) => {
        const next = reduce(old, key, shift, list.loaded());
        return byFilter ? next : { ...next, all: false };
      }),
    [list, byFilter],
  );
  const click = useCallback((id: string, shift: boolean) => set((old) => reduce({ ...old, cursor: id }, "space", shift, list.loaded())), [list]);
  return { selection, press, click };
}
