import { expect, test } from "vitest";
import { COLUMNS, DEFAULT_SORT, ariaSort, columnsFor, between, commandOf, grouped, nextSort, picked, problemOf, tickOf } from "../views/downloads/list-model.ts";

test("a heading sorts up, then down, then back to the newest first", () => {
  expect(nextSort(DEFAULT_SORT, "name")).toBe("name");
  expect(nextSort("name", "name")).toBe("-name");
  expect(nextSort("-name", "name")).toBe(DEFAULT_SORT);
  expect(nextSort("size", "name")).toBe("name");
});

test("aria-sort tells the direction of the column that sorts and none for the others", () => {
  expect(ariaSort("name", "name")).toBe("ascending");
  expect(ariaSort("-name", "name")).toBe("descending");
  expect(ariaSort("-name", "size")).toBe("none");
  expect(ariaSort("name", null)).toBe("none");
});

test("between lists the loaded ids from one place to the other, in either order", () => {
  const ids = ["a", "b", undefined, "d", "e"];
  expect(between(0, 4, (at) => ids[at])).toEqual(["a", "b", "d", "e"]);
  expect(between(3, 1, (at) => ids[at])).toEqual(["b", "d"]);
});

test("picked flips one id, or adds a range", () => {
  expect([...picked(new Set(), [], "a")]).toEqual(["a"]);
  expect([...picked(new Set(["a"]), [], "a")]).toEqual([]);
  expect([...picked(new Set(["z"]), ["a", "b"], "b")].sort()).toEqual(["a", "b", "z"]);
});

const key = (name: string, extra: Partial<{ shiftKey: boolean; ctrlKey: boolean; metaKey: boolean; altKey: boolean }> = {}) => ({ key: name, shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, ...extra });

test("a key says what it asks of the list", () => {
  expect(commandOf(key("ArrowDown"))).toEqual({ kind: "press", key: "down" });
  expect(commandOf(key("ArrowUp", { shiftKey: true }))).toEqual({ kind: "press", key: "up" });
  expect(commandOf(key(" "))).toEqual({ kind: "press", key: "space" });
  expect(commandOf(key("Escape"))).toEqual({ kind: "press", key: "escape" });
  expect(commandOf(key("a", { ctrlKey: true }))).toEqual({ kind: "press", key: "all" });
  expect(commandOf(key("A", { metaKey: true }))).toEqual({ kind: "press", key: "all" });
  expect(commandOf(key("p"))).toEqual({ kind: "toggle" });
  expect(commandOf(key("P", { shiftKey: true }))).toEqual({ kind: "toggle" });
  expect(commandOf(key("Delete"))).toEqual({ kind: "remove" });
  expect(commandOf(key("ContextMenu"))).toEqual({ kind: "menu" });
  expect(commandOf(key("F10", { shiftKey: true }))).toEqual({ kind: "menu" });
});

test("a key with another meaning is left alone", () => {
  expect(commandOf(key("F10"))).toBeUndefined();
  expect(commandOf(key("x"))).toBeUndefined();
  expect(commandOf(key("c", { ctrlKey: true }))).toBeUndefined();
  expect(commandOf(key("p", { altKey: true }))).toBeUndefined();
  expect(commandOf(key("ArrowDown", { altKey: true }))).toBeUndefined();
});

test("the box in the head is all, none or some", () => {
  expect(tickOf(true, 0, 5)).toBe(true);
  expect(tickOf(false, 5, 5)).toBe(true);
  expect(tickOf(false, 0, 5)).toBe(false);
  expect(tickOf(false, 2, 5)).toBe("some");
});

test("a row that another client removed is no problem, any other code is told", () => {
  const item = (id: string, ok: boolean, code: string | null) => ({ id, ok, code });
  expect(problemOf({ kind: "failed", code: "engine.unreachable" })).toBe("engine.unreachable");
  expect(problemOf({ kind: "done", id: "op", undoUntil: null, results: [item("a", true, null), item("b", false, "download.missing")] })).toBeUndefined();
  expect(problemOf({ kind: "done", id: "op", undoUntil: null, results: [item("a", false, "file.locked"), item("b", false, "download.missing")] })).toBe("file.locked");
  expect(problemOf({ kind: "done", id: "op", undoUntil: null, results: [item("a", false, null)] })).toBeUndefined();
});

test("numbers have the groups of the language", () => {
  expect(grouped(10000, "vi")).toBe("10.000");
  expect(grouped(10000, "en")).toBe("10,000");
});

test("simple mode has name, progress, speed and time left and no size; full adds four more", () => {
  expect(columnsFor("simple").map((c) => c.id)).toEqual(["name", "progress", "speed", "left"]);
  expect(columnsFor("full").map((c) => c.id)).toEqual(COLUMNS.map((c) => c.id));
  expect(columnsFor("full").slice(4).map((c) => c.id)).toEqual(["connections", "parts", "lane", "errors"]);
});
