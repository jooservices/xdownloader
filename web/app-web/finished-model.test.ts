import { expect, test } from "vitest";
import { download } from "../data/testkit.ts";
import { checkOf, finishedAddress, offerOf } from "../views/add/finished-model.ts";

test("checked, wrong and not checked follow the verification of the download", () => {
  expect(checkOf(download("a", 1, { verified: "matched" }))).toBe("checked");
  expect(checkOf(download("a", 1, { verified: "mismatched" }))).toBe("wrong");
  expect(checkOf(download("a", 1, { verified: "unchecked" }))).toBe("unchecked");
});

test("a file is offered to open only when it is on the disk and not held back by the scan", () => {
  expect(offerOf(download("a", 1, { presence: "here", scan: "clean" }))).toEqual({ file: true, folder: true, why: null });
  expect(offerOf(download("a", 1, { presence: "here", scan: "unchecked" }))).toEqual({ file: true, folder: true, why: null });
  expect(offerOf(download("a", 1, { presence: "here", scan: "infected" }))).toEqual({ file: false, folder: true, why: "infected" });
  expect(offerOf(download("a", 1, { presence: "gone" }))).toEqual({ file: false, folder: false, why: "gone" });
  expect(offerOf(download("a", 1, { presence: "disk_away" }))).toEqual({ file: false, folder: false, why: "gone" });
});

test("the address carries the ids", () => {
  expect(finishedAddress(["a", "b c"])).toBe("/downloads/finished?ids=a,b%20c");
  expect(finishedAddress([])).toBe("/downloads/finished?ids=");
});
