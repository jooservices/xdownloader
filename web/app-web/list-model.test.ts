import { expect, test } from "vitest";
import { DEFAULT_SORT, ariaSort, between, nextSort, picked } from "../views/downloads/list-model.ts";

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
