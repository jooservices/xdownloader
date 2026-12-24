import { expect, test } from "vitest";
import { pages } from "./pages.ts";

test("every page has a unique id and path", () => {
  expect(new Set(pages.map((page) => page.id)).size).toBe(pages.length);
  expect(new Set(pages.map((page) => page.path)).size).toBe(pages.length);
});
