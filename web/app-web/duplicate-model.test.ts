import { afterEach, expect, test } from "vitest";
import { copyName, dateText, pickWay, recall, remember, waysOf } from "../views/add/duplicate-model.ts";

afterEach(() => globalThis.sessionStorage.clear());

test("opening is offered only with the content of the earlier file and is the default", () => {
  expect(waysOf(true)).toEqual(["open", "replace", "rename"]);
  expect(waysOf(false)).toEqual(["replace", "rename"]);
  expect(pickWay(waysOf(true), "replace")).toBe("replace");
  expect(pickWay(waysOf(false), "open")).toBe("replace");
});

test("a copy gets (2) before the extension, or at the end without one", () => {
  expect(copyName("vlc-3.0.21-win64.exe")).toBe("vlc-3.0.21-win64 (2).exe");
  expect(copyName("README")).toBe("README (2)");
});

test("the day is written as the person reads it", () => {
  expect(dateText("2026-12-14T12:00:00Z", "vi")).toBe("14/12");
  expect(dateText("2026-12-14T12:00:00Z", "en")).toBe("14 Dec");
});

test("the way kept for the batch is read back, cleared, and an unknown value is ignored", () => {
  expect(recall()).toBeUndefined();
  remember("rename");
  expect(recall()).toBe("rename");
  globalThis.sessionStorage.setItem("xd.duplicate.way", "other");
  expect(recall()).toBeUndefined();
  remember("replace");
  remember(undefined);
  expect(recall()).toBeUndefined();
});
