import type { Item, Keep, Ran, Saved, Scope } from "@xdownloader/data";
import type { Language } from "@xdownloader/design/i18n";
import { sizeText } from "./add-model.ts";

const DENIED = "gate.denied";
const UNAVAILABLE = "trash.unavailable";
const MISSING = "download.missing";

export type Outcome =
  | { kind: "refused"; code: string }
  | { kind: "forever"; ids: string[]; kept: number; op: string; until: number | null }
  | { kind: "done"; count: number; op: string; until: number | null }
  | { kind: "none" };

export type Phase = "ask" | "forever" | "done";

export type Notice = { count: number; op: string; until: number | null; undone: boolean };

export type Removal = {
  phase: Phase;
  fault: string | undefined;
  foreverIds: string[];
  notice: Notice | null;
};

export const ASKING: Removal = { phase: "ask", fault: undefined, foreverIds: [], notice: null };

export function idsOf(text: string | null): string[] {
  return (text ?? "").split(",").map((part) => part.trim()).filter((part) => part !== "");
}

/** ids win, then a filter; with neither, only an explicit "everything" (all=1) means every download. */
export function scopeOf(ids: string[], filter: string, everything = false): Scope | undefined {
  if (ids.length > 0) {
    return { ids };
  }
  if (filter === "") {
    return everything ? { filter } : undefined;
  }
  return { filter };
}

const REMOVE = "/downloads/remove";

/** The address of V28 for a choice: its ids, or the filter (or all=1 for no filter) with how many it matches. */
export function removeAddress(scope: Scope, count: number): string {
  if ("ids" in scope) {
    return `${REMOVE}?ids=${scope.ids.map(encodeURIComponent).join(",")}`;
  }
  const how = scope.filter === "" ? "all=1" : `filter=${encodeURIComponent(scope.filter)}`;
  return `${REMOVE}?${how}&count=${count}`;
}

export function countOf(text: string | null): number | undefined {
  if (text === null || !/^\d+$/.test(text)) {
    return undefined;
  }
  return Number(text);
}

export function shownCount(ids: string[], count: number | undefined): number {
  return ids.length > 0 ? ids.length : count ?? 0;
}

export function filesOf(trash: boolean): Keep {
  return trash ? "trash" : "keep";
}

export function sumSizes(sizes: readonly (number | null | undefined)[]): number | null {
  const known = sizes.filter((size): size is number => typeof size === "number");
  return known.length === 0 ? null : known.reduce((total, size) => total + size, 0);
}

export function shownSize(sum: number | null, language: Language, unknown: string): string {
  return sum === null ? unknown : sizeText(sum, language);
}

export function readyOf(ids: string[], seen: Readonly<Record<string, number | null>>): boolean {
  return ids.every((id) => Object.hasOwn(seen, id));
}

/** The gate names the real refusal in values.code. engine.not_ready arrives that way for trash and delete. */
export function reasonOf(item: Item): string | null {
  if (item.ok) {
    return null;
  }
  if (item.code !== DENIED) {
    return item.code;
  }
  return item.values?.code ?? item.code;
}

function unavailableIds(done: Extract<Ran, { kind: "done" }>): string[] {
  return done.results.filter((item) => reasonOf(item) === UNAVAILABLE).map((item) => item.id);
}

function keptCount(done: Extract<Ran, { kind: "done" }>): number {
  return done.results.filter((item) => item.ok).length;
}

function otherCode(done: Extract<Ran, { kind: "done" }>): string | undefined {
  for (const item of done.results) {
    const code = reasonOf(item);
    if (code !== null && code !== MISSING) {
      return code;
    }
  }
  return undefined;
}

export function outcomeOf(done: Ran): Outcome {
  if (done.kind === "failed") {
    return { kind: "refused", code: done.code };
  }
  const ids = unavailableIds(done);
  if (ids.length > 0) {
    const kept = keptCount(done);
    return { kind: "forever", ids, kept, op: done.id, until: kept > 0 ? done.undoUntil : null };
  }
  const kept = keptCount(done);
  if (kept > 0) {
    return { kind: "done", count: kept, op: done.id, until: done.undoUntil };
  }
  const code = otherCode(done);
  return code === undefined ? { kind: "none" } : { kind: "refused", code };
}

export function refusalOf(saved: Saved): string | undefined {
  if (saved.kind === "saved") {
    return undefined;
  }
  return saved.kind === "failed" ? saved.code : "revision.old";
}

function keptNotice(outcome: Extract<Outcome, { kind: "forever" }>, current: Removal): Notice | null {
  if (outcome.kept === 0) {
    return current.notice;
  }
  return { count: outcome.kept, op: outcome.op, until: outcome.until, undone: false };
}

export function afterRun(current: Removal, outcome: Outcome): Removal {
  if (outcome.kind === "refused") {
    return { ...current, fault: outcome.code };
  }
  if (outcome.kind === "none") {
    return { ...current, fault: undefined };
  }
  if (outcome.kind === "forever") {
    return { phase: "forever", fault: undefined, foreverIds: outcome.ids, notice: keptNotice(outcome, current) };
  }
  return {
    phase: "done",
    fault: undefined,
    foreverIds: [],
    notice: { count: outcome.count, op: outcome.op, until: outcome.until, undone: false },
  };
}

export function afterUndo(current: Removal, saved: Saved): Removal {
  const fault = refusalOf(saved);
  if (fault !== undefined || current.notice === null) {
    return { ...current, fault };
  }
  return { ...current, fault: undefined, notice: { ...current.notice, undone: true, until: null } };
}

export function hideUndo(current: Removal): Removal {
  if (current.notice === null) {
    return current;
  }
  return { ...current, notice: { ...current.notice, until: null } };
}

export function backToAsk(current: Removal): Removal {
  return { ...current, phase: "ask", fault: undefined, foreverIds: [] };
}
