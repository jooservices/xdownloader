import { act, renderHook } from "@testing-library/react";
import { expect, test } from "vitest";
import { reduce, selectedTarget, setListSelection, useListSelection, type Selection } from "../views/downloads/useSelection.ts";

const order = ["a", "b", "c", "d", "e"];
const none: Selection = { cursor: null, anchor: null, ids: new Set(), all: false };
const at = (cursor: string, ids: string[] = [], anchor: string | null = cursor): Selection => ({ cursor, anchor, ids: new Set(ids), all: false });
const ids = (s: Selection) => [...s.ids].sort();

test("the first arrow lands on the first row, whichever way it goes", () => {
  expect(reduce(none, "down", false, order).cursor).toBe("a");
  expect(reduce(none, "up", false, order).cursor).toBe("a");
});

test("arrows move the cursor and stop at both ends, the choice stays as it was", () => {
  expect(reduce(at("b", ["e"]), "down", false, order)).toEqual({ cursor: "c", anchor: "c", ids: new Set(["e"]), all: false });
  expect(reduce(at("b"), "up", false, order).cursor).toBe("a");
  expect(reduce(at("a"), "up", false, order).cursor).toBe("a");
  expect(reduce(at("e"), "down", false, order).cursor).toBe("e");
});

test("a cursor that left the list starts again from the first row", () => {
  expect(reduce(at("gone"), "down", false, order).cursor).toBe("a");
});

test("with no rows nothing changes", () => {
  expect(reduce(none, "down", false, [])).toBe(none);
  expect(reduce(none, "space", false, [])).toBe(none);
});

test("shift and arrows add the rows from the place where the choice began", () => {
  const first = reduce(at("b"), "down", true, order);
  expect(first.cursor).toBe("c");
  expect(first.anchor).toBe("b");
  expect(ids(first)).toEqual(["b", "c"]);
  const second = reduce(first, "down", true, order);
  expect(ids(second)).toEqual(["b", "c", "d"]);
  expect(ids(reduce(second, "up", true, order))).toEqual(["b", "c", "d"]);
});

test("shift from no cursor begins at the row it lands on", () => {
  const s = reduce(none, "down", true, order);
  expect(ids(s)).toEqual(["a"]);
});

test("space flips the row of the cursor and ends the range there", () => {
  const one = reduce(at("b"), "space", false, order);
  expect(ids(one)).toEqual(["b"]);
  expect(reduce(one, "space", false, order).ids.size).toBe(0);
  expect(reduce(none, "space", false, order)).toBe(none);
});

test("shift and space add the rows from the anchor to the cursor", () => {
  const s = reduce({ ...at("d"), anchor: "b" }, "space", true, order);
  expect(ids(s)).toEqual(["b", "c", "d"]);
  expect(s.anchor).toBe("b");
});

test("control and A chooses everything that fits the filter, also what is not loaded", () => {
  const s = reduce(at("b"), "all", false, order);
  expect(s.all).toBe(true);
  expect(ids(s)).toEqual(order);
  expect(s.cursor).toBe("b");
});

test("a row taken out of everything leaves the rows that are loaded", () => {
  const s = reduce(reduce(at("b"), "all", false, order), "space", false, order);
  expect(s.all).toBe(false);
  expect(ids(s)).toEqual(["a", "c", "d", "e"]);
});

test("moving with everything chosen keeps everything chosen", () => {
  const s = reduce(reduce(at("b"), "all", false, order), "down", true, order);
  expect(s.all).toBe(true);
});

test("escape chooses none and forgets the anchor, the cursor stays", () => {
  expect(reduce(reduce(at("b"), "all", false, order), "escape", false, order)).toEqual({ cursor: "b", anchor: null, ids: new Set(), all: false });
});

test("after escape a range begins at the cursor, and an anchor that left the list is replaced by it", () => {
  const cleared = reduce(at("b", ["b"]), "escape", false, order);
  expect(ids(reduce(cleared, "down", true, order))).toEqual(["b", "c"]);
  expect(ids(reduce({ ...at("c"), anchor: "gone" }, "space", true, order))).toEqual(["c"]);
});

test("selectedTarget returns explicit ids, a filter for all, or undefined with no selection", () => {
  expect(selectedTarget(none, "", 10)).toBeUndefined();
  expect(selectedTarget(at("a"), "", 10)).toBeUndefined();
  expect(selectedTarget(at("a", ["a", "b"]), "state:paused", 10)).toEqual({ scope: { ids: ["a", "b"] }, count: 2 });
  expect(selectedTarget(reduce(at("a"), "all", false, order), "", 10)).toEqual({ scope: { filter: "" }, count: 10 });
  expect(selectedTarget(reduce(at("a"), "all", false, order), "state:running", 4)).toEqual({ scope: { filter: "state:running" }, count: 4 });
  const view = renderHook(() => useListSelection());
  expect(view.result.current).toBeUndefined();
  act(() => setListSelection({ scope: { ids: ["a", "b"] }, count: 2 }));
  expect(view.result.current).toEqual({ scope: { ids: ["a", "b"] }, count: 2 });
  act(() => setListSelection(undefined));
  expect(view.result.current).toBeUndefined();
  view.unmount();
});
