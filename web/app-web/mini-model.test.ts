import { expect, test } from "vitest";
import { MINI_ROWS, addAddress, dropText, linksOf, lookOf, percentOf } from "../views/downloads/mini-model.ts";

test("three running files are shown", () => {
  expect(MINI_ROWS).toBe(3);
});

test("links are taken from a text: each once, in order, and words that are not links are left", () => {
  expect(linksOf("")).toEqual([]);
  expect(linksOf("hello world")).toEqual([]);
  expect(linksOf("https://a.test/x.zip\nhello\nftp://b.test/y.iso  https://a.test/x.zip")).toEqual(["https://a.test/x.zip", "ftp://b.test/y.iso"]);
  expect(linksOf("magnet:?xt=urn:btih:abc")).toEqual(["magnet:?xt=urn:btih:abc"]);
});

test("a drop gives the list of addresses first and the plain text when there is none", () => {
  const both = { getData: (type: string) => (type === "text/uri-list" ? "https://a.test/1" : "text") };
  const plain = { getData: (type: string) => (type === "text/plain" ? "https://a.test/2" : "") };
  expect(dropText(both)).toBe("https://a.test/1");
  expect(dropText(plain)).toBe("https://a.test/2");
  expect(dropText({ getData: () => "" })).toBe("");
});

test("one link opens the add dialog with it, several open the list dialog", () => {
  expect(addAddress(["https://a.test/x y.zip"])).toBe("/downloads/add?link=https%3A%2F%2Fa.test%2Fx%20y.zip");
  expect(addAddress(["https://a.test/1", "https://a.test/2"])).toBe("/downloads/add/many?link=https%3A%2F%2Fa.test%2F1%0Ahttps%3A%2F%2Fa.test%2F2");
});

test("the percent is whole, stops at 100 and is unknown without a size", () => {
  expect(percentOf(50, 200)).toBe(25);
  expect(percentOf(300, 200)).toBe(100);
  expect(percentOf(5, null)).toBeNull();
  expect(percentOf(5, 0)).toBeNull();
});

test("the look of the page is its attributes, the sheets with an address as links and the others as text", () => {
  const from = {
    documentElement: { attributes: [{ name: "lang", value: "vi" }, { name: "data-text-size", value: "normal" }] },
    styleSheets: [
      { href: "https://app.test/a.css", cssRules: [{ cssText: "ignored" }] },
      { href: null, cssRules: [{ cssText: "a { color: red }" }, { cssText: "b { color: blue }" }] },
    ],
  };
  expect(lookOf(from)).toEqual({
    attributes: [{ name: "lang", value: "vi" }, { name: "data-text-size", value: "normal" }],
    links: ["https://app.test/a.css"],
    styles: ["a { color: red }\nb { color: blue }"],
  });
});
