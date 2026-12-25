import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { renderToString } from "react-dom/server";
import { expect, test } from "vitest";
import { LanguageProvider, bytes, speed, translate, useLanguage, useText } from "./index.ts";
import { baseKey, checkKeys, missingKeys } from "./check.ts";
import en from "./en.json" with { type: "json" };
import vi from "./vi.json" with { type: "json" };

const table = { "a.hello": "Xin chào {name}, {count} tệp", "a.plain": "Thường" };

function Probe() {
  const t = useText();
  return createElement("p", null, t("list.empty"));
}

function page(language?: "vi" | "en"): string {
  const probe = createElement(Probe);
  if (language === undefined) {
    return renderToString(probe);
  }
  return renderToString(createElement(LanguageProvider, { language }, probe));
}

test("translate fills named values", () => {
  expect(translate(table, "a.hello", { name: "An", count: 3 })).toBe("Xin chào An, 3 tệp");
});

test("translate keeps a placeholder with no value and a text with no values", () => {
  expect(translate(table, "a.hello", { name: "An" })).toBe("Xin chào An, {count} tệp");
  expect(translate(table, "a.plain")).toBe("Thường");
});

test("the language changes the page, Vietnamese is the default", () => {
  expect(page()).toContain(vi["list.empty"]);
  expect(page("vi")).toContain(vi["list.empty"]);
  expect(page("en")).toContain(en["list.empty"]);
});

test("bytes: Vietnamese and English separators, 1 MB = 1,000,000 bytes", () => {
  expect(bytes(41_800_000, "vi")).toBe("41,8 MB");
  expect(bytes(41_800_000, "en")).toBe("41.8 MB");
  expect(bytes(1_284_000_000, "vi")).toBe("1.284 MB");
  expect(bytes(1_284_000_000, "en")).toBe("1,284 MB");
  expect(bytes(0, "en")).toBe("0.0 MB");
});

test("speed: MB/s and Mbit/s", () => {
  expect(speed(52_000_000, "MB/s", "vi")).toBe("52,0 MB/s");
  expect(speed(52_000_000, "Mbit/s", "vi")).toBe("416,0 Mbit/s");
  expect(speed(52_000_000, "Mbit/s", "en")).toBe("416.0 Mbit/s");
});

test("both files have the same keys", () => {
  expect(missingKeys(vi, en)).toEqual([]);
  expect(missingKeys({ a: "1", b: "2" }, { b: "2", c: "3" })).toEqual(["a"]);
});

test("checkKeys names the missing key and returns 1", () => {
  const lines: string[] = [];
  expect(checkKeys({ a: "1", b: "2" }, { a: "1" }, (line) => lines.push(line))).toBe(1);
  expect(lines).toEqual(["i18n: key b is missing in en.json"]);
  expect(checkKeys({ a: "1" }, { a: "1" }, (line) => lines.push(line))).toBe(0);
  expect(lines).toHaveLength(1);
  expect(checkKeys({ a: "1" }, { a: "1", z: "2" }, (line) => lines.push(line))).toBe(1);
  expect(lines[1]).toBe("i18n: key z is missing in vi.json");
});

test("the runner reads the files and exits with 1 when a key is missing", () => {
  const run = fileURLToPath(new URL("./run.ts", import.meta.url));
  const dir = mkdtempSync(join(tmpdir(), "i18n-"));
  writeFileSync(join(dir, "vi.json"), '{"list.empty":"x"}');
  writeFileSync(join(dir, "en.json"), "{}");
  const bad = spawnSync("node", [run, dir], { encoding: "utf8" });
  expect(bad.status).toBe(1);
  expect(bad.stdout).toContain("key list.empty is missing in en.json");
  writeFileSync(join(dir, "en.json"), '{"list.empty":"y"}');
  expect(spawnSync("node", [run, dir]).status).toBe(0);
  rmSync(dir, { recursive: true });
});

test("useLanguage gives the language of the provider, Vietnamese without one", () => {
  function Which() {
    return createElement("p", null, useLanguage());
  }
  const html = (language?: "vi" | "en") =>
    renderToString(
      language ? createElement(LanguageProvider, { language }, createElement(Which)) : createElement(Which),
    );
  expect(html()).toContain("vi");
  expect(html("en")).toContain("en");
});

const COUNT_KEYS = Object.keys(en).filter((key) => en[key as keyof typeof en].includes("{count}"));

function Count(props: { language: "vi" | "en"; count: number }) {
  const t = useText();
  return createElement("p", null, t("list.files", { count: props.count }));
}

function files(language: "vi" | "en", count: number): string {
  const node = createElement(Count, { language, count });
  return renderToString(createElement(LanguageProvider, { language }, node)).replace(/<[^>]+>/g, "");
}

test("AC1: English, count 1 uses the singular", () => {
  expect(files("en", 1)).toBe("1 file");
});

test("AC2: English, counts 0 and 2 use the plural", () => {
  expect(files("en", 0)).toBe("0 files");
  expect(files("en", 2)).toBe("2 files");
});

test("AC3: Vietnamese keeps one form for every count", () => {
  expect(files("vi", 1)).toBe("1 file");
  expect(files("vi", 2)).toBe("2 file");
});

test("regression: English with count 1 shows no plural noun in any count text", () => {
  expect(COUNT_KEYS.length).toBeGreaterThanOrEqual(7);
  const keys = [...new Set(COUNT_KEYS.map(baseKey))];
  const lines = keys.map((key) => translate(en, key, { count: 1 }, "en"));
  lines.forEach((line) => expect(line).not.toMatch(/\bfiles\b|\bresults\b/));
});

test("translate falls back from a missing form to .other, then to the plain key", () => {
  const forms = { "k.other": "{count} many", "p": "{count} plain" };
  expect(translate(forms, "k", { count: 1 }, "en")).toBe("1 many");
  expect(translate(forms, "p", { count: 1 }, "en")).toBe("1 plain");
  expect(translate(forms, "p", { count: "1" }, "en")).toBe("1 plain");
});

test("plural forms count as their base key in the key check", () => {
  expect(baseKey("list.files.one")).toBe("list.files");
  expect(baseKey("list.files")).toBe("list.files");
  expect(missingKeys({ "a.one": "x" }, { a: "y" })).toEqual([]);
  expect(missingKeys({ a: "x" }, { "a.other": "y" })).toEqual([]);
});

test("a key with no text is shown as the key", () => {
  expect(translate({}, "x.y", { count: 2 }, "en")).toBe("x.y");
});
