import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";
import { translate } from "../i18n/index.ts";
import en from "../i18n/en.json" with { type: "json" };
import vi from "../i18n/vi.json" with { type: "json" };
import { describeError, errors, isCode } from "./catalogue.ts";
import { ACTION_IDS, CODES } from "./codes.ts";

const ROOT = fileURLToPath(new URL("../../..", import.meta.url));
function read(path: string): string {
  return readFileSync(join(ROOT, path), "utf8").replace(/\r\n/g, "\n");
}

const TOMLS = read("api/errors.toml");

type Row = { code: string; values: string[]; actions: string[] };

function rows(): Row[] {
  return TOMLS.split(/\n\n+/)
    .filter((block) => block.startsWith('["'))
    .map((block) => {
      const list = (name: string): string[] =>
        [...(block.match(new RegExp(`^${name} = \\[(.*)\\]`, "m"))?.[1] ?? "").matchAll(/"([^"]+)"/g)].map(
          (hit) => hit[1] ?? "",
        );
      return {
        code: block.match(/^\["([^"]+)"\]/)?.[1] ?? "",
        values: list("values"),
        actions: list("actions"),
      };
    });
}

function holes(text: string): string[] {
  return [...text.matchAll(/\{(\w+)\}/g)].map((hit) => hit[1] ?? "");
}

test("AC3 every code has a title, a sentence and a working action in both languages", () => {
  for (const row of rows()) {
    const { entry, values } = describeError(
      row.code,
      Object.fromEntries(row.values.map((name) => [name, `sample_${name}`])),
    );
    expect(entry.actions[0], row.code).toBeDefined();
    for (const table of [vi, en]) {
      const title = translate(table, entry.title, values);
      const text = translate(table, entry.text, values);
      expect(title.length, row.code).toBeGreaterThan(0);
      expect(text.length, row.code).toBeGreaterThan(0);
      expect(text, row.code).not.toMatch(/\{\w+\}/);
      expect(title, row.code).not.toMatch(/\{\w+\}/);
      entry.actions.forEach((action) => {
        expect(translate(table, `error.action.${action}`).length, row.code).toBeGreaterThan(0);
      });
    }
  }
});

test("a sentence uses only the values that the code lists", () => {
  for (const row of rows()) {
    for (const table of [vi, en]) {
      const entry = errors[row.code as keyof typeof errors];
      const used = holes(table[entry.text]).concat(holes(table[entry.title]));
      expect(row.values, row.code).toEqual(expect.arrayContaining(used));
    }
  }
});

test("the catalogue, the code list and errors.toml hold the same codes", () => {
  const listed = rows().map((row) => row.code);
  expect([...CODES].sort()).toEqual([...listed].sort());
  expect(Object.keys(errors).sort()).toEqual([...listed].sort());
});

test("the actions of the catalogue are the actions of errors.toml, main button first", () => {
  for (const row of rows()) {
    expect(errors[row.code as keyof typeof errors].actions, row.code).toEqual(row.actions);
    row.actions.forEach((action) => expect(ACTION_IDS).toContain(action));
  }
  expect(errors["source.link_expired"].actions).toEqual(["relink", "paste_link"]);
  expect(errors["disk.full"].actions[0]).toBe("free_space");
});

test("every action id has a label and no label is without an id", () => {
  const labelled = Object.keys(vi)
    .filter((key) => key.startsWith("error.action."))
    .map((key) => key.slice("error.action.".length));
  expect(labelled.sort()).toEqual([...ACTION_IDS].sort());
});

test("AC2 an unknown code gets the general text with the code in it", () => {
  const { entry, values } = describeError("future.thing");
  expect(isCode("future.thing")).toBe(false);
  expect(isCode("disk.full")).toBe(true);
  expect(entry.title).toBe("error.unknown.title");
  expect(entry.actions).toEqual(["report"]);
  for (const table of [vi, en]) {
    expect(translate(table, entry.text, values)).toContain("future.thing");
  }
});

test("a known code keeps the values it came with", () => {
  const { entry, values } = describeError("disk.full", { missing_bytes: "4096" });
  expect(translate(en, entry.text, values)).toContain("4096");
  expect(translate(vi, entry.text, values)).toContain("4096");
});

function runGate(extra: { rust: string; web?: string; eol?: string }): { status: number | null; out: string } {
  const eol = extra.eol ?? "\n";
  const dir = mkdtempSync(join(tmpdir(), "xd-errors-gate-"));
  try {
    mkdirSync(join(dir, "tools/gates"), { recursive: true });
    mkdirSync(join(dir, "api"), { recursive: true });
    mkdirSync(join(dir, "web/design/errors"), { recursive: true });
    mkdirSync(join(dir, "engine/core/src"), { recursive: true });
    mkdirSync(join(dir, "engine/core/tests"), { recursive: true });
    mkdirSync(join(dir, "apps"), { recursive: true });
    writeFileSync(join(dir, "tools/gates/errors.sh"), read("tools/gates/errors.sh"));
    writeFileSync(join(dir, "api/errors.toml"), read("api/errors.toml").replace(/\n/g, eol));
    writeFileSync(
      join(dir, "web/design/errors/codes.ts"),
      (extra.web ?? read("web/design/errors/codes.ts")).replace(/\n/g, eol),
    );
    writeFileSync(join(dir, "engine/core/src/lib.rs"), extra.rust);
    writeFileSync(join(dir, "engine/core/tests/t.rs"), 'fn t() { Failure::new("test.only"); }\n');
    const run = spawnSync("bash", ["tools/gates/errors.sh"], { cwd: dir, encoding: "utf8" });
    return { status: run.status, out: run.stdout };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("AC1 a code in the engine without an entry fails the gate and is printed", () => {
  const run = runGate({ rust: 'fn f() { Failure::new("disk.melted") }\n' });
  expect(run.status).toBe(1);
  expect(run.out).toContain("errors: disk.melted");
  expect(run.out).not.toContain("test.only");
});

test("the gate passes when every code is known, and skips test code in a source file", () => {
  const run = runGate({
    rust: 'fn f() { Failure::new("disk.full") }\n#[cfg(test)]\nmod t { fn g() { Failure::new("made.up") } }\n',
  });
  expect(run.out).toBe("");
  expect(run.status).toBe(0);
});

test("the gate names a code that errors.toml has and the catalogue has not, and the reverse", () => {
  const web = read("web/design/errors/codes.ts")
    .replace('  "disk.full",\n', "")
    .replace('  "disk.failed",\n', '  "disk.failed",\n  "web.extra",\n');
  const run = runGate({ rust: "fn f() {}\n", web });
  expect(run.status).toBe(1);
  expect(run.out).toContain("errors: disk.full is in api/errors.toml but has no entry");
  expect(run.out).toContain("errors: web.extra is in web/design/errors/codes.ts but not in");
});

test("the gate reads files that were checked out with Windows line ends", () => {
  const run = runGate({ rust: 'fn f() { Failure::new("disk.full") }\n', eol: "\r\n" });
  expect(run.out).toBe("");
  expect(run.status).toBe(0);
});
