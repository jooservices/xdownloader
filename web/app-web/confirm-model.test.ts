import { expect, test } from "vitest";
import type { Item, Ran } from "../data/operations.ts";
import type { Saved } from "../data/store.ts";
import {
  ASKING, afterRun, afterUndo, backToAsk, countOf, filesOf, hideUndo, idsOf, outcomeOf, readyOf, reasonOf, refusalOf, removeAddress, scopeOf, shownCount, shownSize, sumSizes,
} from "../views/add/confirm-model.ts";

function item(id: string, ok: boolean, code: string | null, values?: Record<string, string>): Item {
  return values === undefined ? { id, ok, code } : { id, ok, code, values };
}

function ran(results: Item[], undoUntil: number | null = 9_000): Extract<Ran, { kind: "done" }> {
  return { kind: "done", id: "op_1", results, undoUntil };
}

test("ids, scope and the count come from the query, and ids win over a filter", () => {
  expect(idsOf(null)).toEqual([]);
  expect(idsOf("")).toEqual([]);
  expect(idsOf(" rm1, ,rm2 ")).toEqual(["rm1", "rm2"]);
  expect(scopeOf(["rm1"], "state:paused")).toEqual({ ids: ["rm1"] });
  expect(scopeOf([], "state:paused")).toEqual({ filter: "state:paused" });
  expect(scopeOf([], "")).toBeUndefined();
  expect(countOf(null)).toBeUndefined();
  expect(countOf("")).toBeUndefined();
  expect(countOf("4.5")).toBeUndefined();
  expect(countOf("4")).toBe(4);
  expect(countOf("0")).toBe(0);
  expect(shownCount(["rm1"], 9)).toBe(1);
  expect(shownCount([], 4)).toBe(4);
  expect(shownCount([], undefined)).toBe(0);
});

test("the box chooses keep or trash, and a size is the sum of the known files", () => {
  expect(filesOf(false)).toBe("keep");
  expect(filesOf(true)).toBe("trash");
  expect(sumSizes([])).toBeNull();
  expect(sumSizes([null, undefined])).toBeNull();
  expect(sumSizes([1_000, null, 200])).toBe(1_200);
  expect(shownSize(null, "vi", "chưa rõ dung lượng")).toBe("chưa rõ dung lượng");
  expect(shownSize(1_200_000_000, "vi", "x")).toBe("1,2 GB");
  expect(shownSize(1_200_000_000, "en", "x")).toBe("1.2 GB");
});

test("a denied item is read by the code the gate names", () => {
  expect(reasonOf(item("a", true, null))).toBeNull();
  expect(reasonOf(item("a", false, "disk.full"))).toBe("disk.full");
  expect(reasonOf(item("a", false, null))).toBeNull();
  expect(reasonOf(item("a", false, "gate.denied", { code: "engine.not_ready" }))).toBe("engine.not_ready");
  expect(reasonOf(item("a", false, "gate.denied", {}))).toBe("gate.denied");
  expect(reasonOf(item("a", false, "gate.denied"))).toBe("gate.denied");
});

test("the outcome is a refusal, a second ask, a finished removal, or nothing", () => {
  expect(outcomeOf({ kind: "failed", code: "engine.unreachable" })).toEqual({ kind: "refused", code: "engine.unreachable" });
  const gone = item("b", false, "trash.unavailable");
  expect(outcomeOf(ran([item("a", true, null), gone, item("c", false, "trash.unavailable")], 5_000))).toEqual({
    kind: "forever", ids: ["b", "c"], kept: 1, op: "op_1", until: 5_000,
  });
  expect(outcomeOf(ran([gone], null))).toMatchObject({ kind: "forever", kept: 0, until: null });
  expect(outcomeOf(ran([item("a", false, "gate.denied", { code: "engine.not_ready" })]))).toEqual({ kind: "refused", code: "engine.not_ready" });
  expect(outcomeOf(ran([item("a", false, "disk.full")]))).toEqual({ kind: "refused", code: "disk.full" });
  expect(outcomeOf(ran([item("a", false, "download.missing"), item("b", false, null)]))).toEqual({ kind: "none" });
  expect(outcomeOf(ran([]))).toEqual({ kind: "none" });
  expect(outcomeOf(ran([item("a", true, null), item("b", false, "download.missing")], null))).toEqual({
    kind: "done", count: 1, op: "op_1", until: null,
  });
});

test("undo and the step that follows a result keep the choice that is still open", () => {
  const saved: Saved = { kind: "saved" };
  const failed: Saved = { kind: "failed", code: "operation.expired" };
  expect(refusalOf(saved)).toBeUndefined();
  expect(refusalOf(failed)).toBe("operation.expired");
  expect(refusalOf({ kind: "conflict" })).toBe("revision.old");
  const notice = { count: 2, op: "op_1", until: 5_000, undone: false };
  const asked = { ...ASKING, notice };
  expect(afterUndo(asked, saved).notice).toEqual({ ...notice, undone: true, until: null });
  expect(afterUndo(asked, failed)).toMatchObject({ fault: "operation.expired", notice });
  expect(afterUndo(ASKING, saved)).toEqual({ ...ASKING, fault: undefined });
  expect(afterUndo(ASKING, { kind: "conflict" }).fault).toBe("revision.old");
  expect(hideUndo(ASKING)).toEqual(ASKING);
  expect(hideUndo(asked).notice?.until).toBeNull();
  expect(backToAsk({ phase: "forever", fault: "x", foreverIds: ["b"], notice })).toEqual({ ...ASKING, notice });
});

test("a run moves the dialog, and the sizes are ready when every id has been seen", () => {
  const gone = outcomeOf(ran([item("b", false, "trash.unavailable")], null));
  expect(afterRun(ASKING, { kind: "refused", code: "engine.not_ready" })).toEqual({ ...ASKING, fault: "engine.not_ready" });
  expect(afterRun({ ...ASKING, fault: "x" }, { kind: "none" })).toEqual(ASKING);
  expect(afterRun(ASKING, gone)).toMatchObject({ phase: "forever", foreverIds: ["b"], notice: null });
  const partial = outcomeOf(ran([item("a", true, null), item("b", false, "trash.unavailable")], 5_000));
  expect(afterRun(ASKING, partial).notice).toEqual({ count: 1, op: "op_1", until: 5_000, undone: false });
  const held = afterRun(ASKING, partial);
  expect(afterRun(held, { kind: "done", count: 1, op: "op_2", until: null }).notice).toEqual({ count: 1, op: "op_2", until: null, undone: false });
  expect(readyOf([], {})).toBe(true);
  expect(readyOf(["a", "b"], { a: 1 })).toBe(false);
  expect(readyOf(["a"], { a: null })).toBe(true);
});

test("removeAddress writes ids, a filter with its count, or everything with its count", () => {
  expect(removeAddress({ ids: ["a", "b"] }, 2)).toBe("/downloads/remove?ids=a,b");
  expect(removeAddress({ filter: "state:paused" }, 7)).toBe("/downloads/remove?filter=state%3Apaused&count=7");
  expect(removeAddress({ filter: "" }, 12)).toBe("/downloads/remove?all=1&count=12");
});

test("scopeOf reads all=1 as everything, and ids and a filter still win over it", () => {
  expect(scopeOf([], "", true)).toEqual({ filter: "" });
  expect(scopeOf(["a"], "", true)).toEqual({ ids: ["a"] });
  expect(scopeOf([], "state:paused", true)).toEqual({ filter: "state:paused" });
  expect(scopeOf([], "", false)).toBeUndefined();
});
